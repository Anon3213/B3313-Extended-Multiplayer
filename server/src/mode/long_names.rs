//! Every line the games say, played by as many players as a session holds with names as long
//! as a name may be: none may be longer than the chat holds, as `Message::new` would cut it.

use super::{Back, Collected, Game, Judged, Present, Said};
use crate::hide_and_seek::{self, HideAndSeek};
use crate::hunt::{self, Hunt};
use crate::race::{self, Race};
use crate::stars::{KnownStar, Pool};
use crate::tag::{self, Tag};
use crate::where_am_i::{self, WhereAmI};
use b3313_protocol::secure::Token;
use b3313_protocol::{
    MAX_MESSAGE_LENGTH, MAX_NAME_LENGTH, Mode, PlayerId, Position, SESSION_SIZE, Star, Vitals,
    Whereabouts,
};
use std::time::{Duration, Instant};

/// The level everyone plays in, in area 1 unless moved.
const LEVEL: i16 = 9;
const SECOND: Duration = Duration::from_secs(1);

fn id(number: usize) -> PlayerId {
    let player = u8::try_from(number).ok().and_then(PlayerId::new);
    player.unwrap_or_else(|| unreachable!("{number} is a player's number"))
}

fn token() -> Token {
    Token::generate().unwrap_or_else(|_| unreachable!("the system gives random numbers"))
}

/// A name as long as a name may be, ending in `number`.
fn long_name(number: usize) -> String {
    let end = format!("{number:02}");
    format!("{}{end}", "W".repeat(MAX_NAME_LENGTH - end.len()))
}

/// The place in area 1 where player `number` stands unless moved: apart from everyone.
fn apart(number: usize) -> Whereabouts {
    let x = 1000.0 * f32::from(u8::try_from(number).unwrap_or_default());
    Whereabouts {
        level: LEVEL,
        area: 1,
        position: [x, 0.0, 0.0],
    }
}

/// A full session, and every line its game said.
struct Crowd {
    names: Vec<String>,
    tokens: Vec<Token>,
    places: Vec<Option<Whereabouts>>,
    deaths: Vec<u8>,
    here: Vec<bool>,
    lines: Vec<String>,
}

impl Crowd {
    fn new() -> Self {
        Self {
            names: (0..SESSION_SIZE).map(long_name).collect(),
            tokens: (0..SESSION_SIZE).map(|_| token()).collect(),
            places: (0..SESSION_SIZE)
                .map(|number| Some(apart(number)))
                .collect(),
            deaths: vec![0; SESSION_SIZE],
            here: vec![true; SESSION_SIZE],
            lines: Vec::new(),
        }
    }

    fn roll(&self) -> Vec<Present> {
        (0..SESSION_SIZE)
            .filter(|&number| self.here.get(number).copied().unwrap_or_default())
            .map(|number| {
                let whereabouts = self.places.get(number).copied().flatten();
                let deaths = self.deaths.get(number).copied().unwrap_or_default();
                Present {
                    player: id(number),
                    name: self.names.get(number).cloned().unwrap_or_default(),
                    token: self.tokens.get(number).copied().unwrap_or_else(token),
                    whereabouts,
                    vitals: whereabouts.map(|_| Vitals {
                        health: Some(Vitals::MAX_WEDGES),
                        deaths,
                    }),
                }
            })
            .collect()
    }

    fn hear(&mut self, said: Said) {
        self.lines.extend(said.everyone);
        self.lines.extend(said.to.into_iter().map(|(_, line)| line));
    }

    fn tick(&mut self, game: &mut dyn Game, now: Instant) {
        let mut said = Said::default();
        game.tick(&self.roll(), &|_| false, now, &mut said);
        self.hear(said);
    }

    fn put(&mut self, number: usize, place: Option<Whereabouts>) {
        if let Some(slot) = self.places.get_mut(number) {
            *slot = place;
        }
    }

    fn place(&self, number: usize) -> Option<Whereabouts> {
        self.places.get(number).copied().flatten()
    }

    fn die(&mut self, number: usize) {
        if let Some(deaths) = self.deaths.get_mut(number) {
            *deaths = deaths.wrapping_add(1);
        }
    }

    /// Player `number` leaves for good, and someone else joins under the number.
    fn replace(&mut self, game: &mut dyn Game, number: usize, now: Instant) {
        game.entrants().lost(id(number));
        if let Some(here) = self.here.get_mut(number) {
            *here = false;
        }
        self.tick(game, now);
        if let (Some(here), Some(slot)) = (self.here.get_mut(number), self.tokens.get_mut(number)) {
            *here = true;
            *slot = token();
        }
        self.tick(game, now);
    }

    /// Player `number` leaves for now and is back as themselves.
    fn rejoin(&mut self, game: &mut dyn Game, number: usize, now: Instant) {
        game.entrants().lost(id(number));
        let shown = self.tokens.get(number).copied().unwrap_or_else(token);
        let given = token();
        game.entrants().came_back(Back {
            player: id(number),
            shown,
            given,
            seated: true,
        });
        if let Some(slot) = self.tokens.get_mut(number) {
            *slot = given;
        }
        self.tick(game, now);
    }

    fn stop(&mut self, game: &mut dyn Game, now: Instant) {
        let mut said = Said::default();
        game.stop(&long_name(99), now, &mut said);
        self.hear(said);
    }

    fn hit(&mut self, game: &mut dyn Game, (attacker, target): (usize, usize), now: Instant) {
        let mut said = Said::default();
        game.hit_landed(id(attacker), id(target), now, &mut said);
        self.hear(said);
    }

    /// Player `number` collects `star` where it is, the session having known it there or not.
    fn collect(
        &mut self,
        game: &mut dyn Game,
        (number, star): (usize, &Star),
        known: bool,
        now: Instant,
    ) -> Judged {
        let at = Whereabouts {
            level: star.level,
            area: star.area,
            position: star.position.get(),
        };
        let collected = Collected {
            player: id(number),
            name: self.names.get(number).cloned().unwrap_or_default(),
            star,
            at,
            recorded: known.then_some(at.position),
        };
        let mut said = Said::default();
        let judged = game.star_collected(&collected, now, &mut said);
        self.hear(said);
        judged
    }
}

/// The players whose numbers `is` holds.
fn numbers(is: impl Fn(PlayerId) -> bool) -> Vec<usize> {
    (0..SESSION_SIZE).filter(|&number| is(id(number))).collect()
}

fn hide_and_seek(crowd: &mut Crowd, now: Instant) {
    let start = hide_and_seek::Start::parse("30s 3m").unwrap_or_else(|_| unreachable!("a /hide"));
    let sides = |game: &HideAndSeek, now| match game.told(now) {
        Mode::HideAndSeek(told) => told,
        _ => unreachable!("hide-and-seek"),
    };
    let begin = |crowd: &mut Crowd| {
        let mut said = Said::default();
        let game = HideAndSeek::new(&start, &crowd.roll(), Some(id(0)), (7, now), &mut said);
        crowd.hear(said);
        game.unwrap_or_else(|why| unreachable!("{why}"))
    };

    let mut game = begin(crowd);
    for seconds in [10, 20, 25, 30] {
        crowd.tick(&mut game, now + SECOND * seconds);
    }
    let told = sides(&game, now);
    let seekers = numbers(|player| told.seekers.contains(player));
    let hiders = numbers(|player| told.hiders.contains(player));
    let seeker = seekers.first().copied().unwrap_or_default();
    let mut at = now + SECOND * 31;
    // Found by a touch, one at a time.
    for &hider in hiders.iter().take(5) {
        crowd.put(hider, crowd.place(seeker));
        crowd.tick(&mut game, at);
        crowd.put(hider, Some(apart(hider)));
        at += SECOND;
    }
    let mut rest = hiders.iter().copied().skip(5);
    let (hit, dies, leaves, away) = (rest.next(), rest.next(), rest.next(), rest.next());
    let [Some(hit), Some(dies), Some(leaves), Some(away)] = [hit, dies, leaves, away] else {
        unreachable!("enough hiders");
    };
    crowd.hit(&mut game, (seeker, hit), at);
    for _ in 0..2 {
        crowd.die(dies);
        crowd.tick(&mut game, at);
    }
    crowd.rejoin(&mut game, away, at);
    crowd.replace(&mut game, leaves, at);
    crowd.put(away, None);
    crowd.tick(&mut game, at);
    crowd.tick(&mut game, now + SECOND * 31 + Duration::from_mins(3));

    // Stopped with everyone hiding, then won by finding everyone.
    let mut game = begin(crowd);
    crowd.stop(&mut game, now);
    let mut game = begin(crowd);
    crowd.tick(&mut game, now + SECOND * 30);
    let told = sides(&game, now);
    for hider in numbers(|player| told.hiders.contains(player)) {
        crowd.hit(&mut game, (0, hider), now + SECOND * 40);
    }
}

fn hunt(crowd: &mut Crowd, now: Instant) {
    let begin = |crowd: &mut Crowd, words: &str| {
        let start = hunt::Start::parse(words).unwrap_or_else(|why| unreachable!("{why}"));
        let mut said = Said::default();
        let game = Hunt::new(&start, &crowd.roll(), &[], (7, now), &mut said);
        crowd.hear(said);
        let mut game = game.unwrap_or_else(|why| unreachable!("{why}"));
        crowd.tick(&mut game, now + hunt::HEAD_START);
        let runners = match game.told(now) {
            Mode::Hunt(told) => numbers(|player| told.runners.contains(player)),
            _ => unreachable!("a hunt"),
        };
        let hunter = (0..SESSION_SIZE).find(|number| !runners.contains(number));
        (game, runners, hunter.unwrap_or_default())
    };

    let (mut game, runners, hunter) = begin(crowd, "15 runners 50 stars 9 lives 60m");
    let at = now + Duration::from_mins(1);
    for (index, &runner) in runners.iter().enumerate() {
        let level = LEVEL + i16::try_from(index).unwrap_or_default();
        let position = Position::new([-32_768.5, -32_768.5, -32_768.5]);
        let position = position.unwrap_or_else(|| unreachable!("a place"));
        let star = Star {
            level,
            area: 255,
            parameters: u32::MAX,
            position,
        };
        crowd.collect(&mut game, (runner, &star), false, at);
        let another = Star {
            parameters: 0,
            ..star
        };
        crowd.collect(&mut game, (runner, &another), false, at);
    }
    let (Some(&first), Some(&second), Some(&last)) =
        (runners.first(), runners.get(1), runners.last())
    else {
        unreachable!("runners");
    };
    crowd.hit(&mut game, (hunter, first), at);
    crowd.die(second);
    crowd.tick(&mut game, at);
    crowd.replace(&mut game, last, at);
    crowd.stop(&mut game, at);

    // With no lives to spare, every runner caught.
    let (mut game, runners, hunter) = begin(crowd, "15 runners 0 lives 60m");
    let mut runners = runners.into_iter();
    if let Some(dies) = runners.next() {
        crowd.die(dies);
        crowd.tick(&mut game, at);
    }
    for runner in runners {
        crowd.hit(&mut game, (hunter, runner), at);
    }
    let (mut game, _, _) = begin(crowd, "1 runner 60m");
    crowd.tick(&mut game, now + hunt::HEAD_START + Duration::from_mins(60));
}

fn tag(crowd: &mut Crowd, now: Instant) {
    let begin = |crowd: &mut Crowd, words: &str| {
        let start = tag::Start::parse(words).unwrap_or_else(|why| unreachable!("{why}"));
        let mut said = Said::default();
        let game = Tag::new(&start, &crowd.roll(), Some(id(0)), (7, now), &mut said);
        crowd.hear(said);
        let mut game = game.unwrap_or_else(|why| unreachable!("{why}"));
        crowd.tick(&mut game, now + tag::HEAD_START);
        game
    };

    // It passed on in turn, each it as long as the others: all lose.
    let mut game = begin(crowd, "4m");
    let mut at = now + tag::HEAD_START;
    for it in 0..SESSION_SIZE {
        let next = (it + 1) % SESSION_SIZE;
        at += SECOND * 15;
        crowd.put(next, crowd.place(it));
        crowd.tick(&mut game, at);
        crowd.put(it, Some(apart(it)));
    }

    // It passed by a hit and for being away; a player who leaves, and one who joins.
    let mut game = begin(crowd, "3m");
    let at = now + tag::HEAD_START + SECOND;
    crowd.hit(&mut game, (0, 1), at);
    crowd.put(1, None);
    crowd.tick(&mut game, at);
    crowd.tick(&mut game, at + tag::IT_AWAY_LIMIT);
    crowd.put(1, Some(apart(1)));
    crowd.replace(&mut game, 2, at + tag::IT_AWAY_LIMIT);
    crowd.tick(&mut game, at + Duration::from_mins(3));
}

fn race(crowd: &mut Crowd, now: Instant) {
    let pool: Vec<KnownStar> = (0..SESSION_SIZE)
        .map(|number| KnownStar {
            level: LEVEL + 1 + i16::try_from(number).unwrap_or_default(),
            area: 255,
            parameters: u32::MAX,
            position: [-32_768.5, -32_768.5, -32_768.5],
            collected: true,
        })
        .collect();
    let taken: Vec<Star> = (pool.iter())
        .filter_map(|known| {
            Some(Star {
                level: known.level,
                area: known.area,
                parameters: known.parameters,
                position: Position::new(known.position)?,
            })
        })
        .collect();
    let begin = |crowd: &mut Crowd, series: bool| {
        let start = race::Start {
            length: Duration::from_mins(30),
            pool: Pool::Collected,
            series,
        };
        let mut said = Said::default();
        let game = Race::new(&start, &pool, &crowd.roll(), (7, now), &mut said);
        crowd.hear(said);
        game.unwrap_or_else(|why| unreachable!("{why}"))
    };

    // Hinted at, a player joining, and one star after another, each to another player: all
    // share the win.
    let mut game = begin(crowd, true);
    for minutes in [2, 4] {
        crowd.tick(&mut game, now + Duration::from_mins(minutes));
    }
    crowd.replace(&mut game, 1, now + Duration::from_mins(4));
    for number in 0..SESSION_SIZE {
        let won = |judged| matches!(judged, Judged::Counted | Judged::Won);
        let mut stars = taken.iter();
        while let Some(star) = stars.next()
            && !won(crowd.collect(&mut game, (number, star), true, now))
        {}
    }

    // One star: timed out, stopped, and won.
    let mut game = begin(crowd, false);
    for minutes in [10, 20, 25, 30] {
        crowd.tick(&mut game, now + Duration::from_mins(minutes));
    }
    let mut game = begin(crowd, false);
    crowd.stop(&mut game, now);
    let mut game = begin(crowd, false);
    for star in &taken {
        crowd.collect(&mut game, (0, star), true, now);
    }
}

fn where_am_i(crowd: &mut Crowd, now: Instant) {
    let home = (LEVEL, 1);
    let places: Vec<(i16, u8)> = (1..=6).map(|area| (LEVEL, area)).collect();
    let start =
        where_am_i::Start::parse("4 rounds 5s 1m").unwrap_or_else(|why| unreachable!("{why}"));
    let begin = |crowd: &mut Crowd| {
        let mut said = Said::default();
        let game = WhereAmI::new(
            &start,
            &crowd.roll(),
            (home, places.clone()),
            (7, now),
            &mut said,
        );
        crowd.hear(said);
        game.unwrap_or_else(|why| unreachable!("{why}"))
    };

    // Each round found by another player alone: four share the win.
    let mut game = begin(crowd);
    let mut at = now;
    for round in 0..4 {
        let target = match game.told(at) {
            Mode::WhereAmI(told) => told.place,
            _ => unreachable!("\"Where am I?\""),
        };
        let Some((level, area)) = target else {
            unreachable!("a place to look at");
        };
        for _ in 0..2 {
            at += SECOND * 5;
            crowd.tick(&mut game, at);
        }
        crowd.put(
            round,
            Some(Whereabouts {
                level,
                area,
                position: [0.0; 3],
            }),
        );
        crowd.tick(&mut game, at);
        crowd.put(round, Some(apart(round)));
        at += Duration::from_mins(1);
        crowd.tick(&mut game, at);
        at += SECOND * 5;
        crowd.tick(&mut game, at);
    }

    let mut game = begin(crowd);
    crowd.replace(&mut game, 3, now);
    crowd.stop(&mut game, now);
}

/// A game played through by a crowd from a time.
type Play = fn(&mut Crowd, Instant);

/// Every line each game says, as players play it with names as long as a name may be, fits
/// in the chat.
#[test]
fn every_line_a_game_says_fits_in_the_chat_whatever_the_names() {
    let now = Instant::now();
    let games: [(&str, Play); 5] = [
        ("hide-and-seek", hide_and_seek),
        ("the hunt", hunt),
        ("tag", tag),
        ("the race", race),
        ("\"Where am I?\"", where_am_i),
    ];
    for (game, play) in games {
        let mut crowd = Crowd::new();
        play(&mut crowd, now);
        // Enough lines to show the game was played through, its lists of names included.
        assert!(crowd.lines.len() > 20, "{game}: {:?}", crowd.lines);
        for line in &crowd.lines {
            assert!(
                line.len() <= MAX_MESSAGE_LENGTH
                    && line.bytes().all(|b| (b' '..=b'~').contains(&b)),
                "{game}, {} characters: {line}",
                line.len()
            );
        }
    }
}
