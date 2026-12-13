use super::super::Selected;
use super::detail::{ACTIVITY, pick_activity};
use crate::dashboard::{Dashboard, Kind, Seat};
use b3313_protocol::metrics::{LinkReport, Losses, Timings, Traffic};
use b3313_protocol::{HitKind, PlayerId};
use b3313_server::Event;
use std::net::{Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

#[test]
fn a_players_details_list_what_they_did_newest_first_without_their_link_reports() {
    let (Some(luigi), Some(peach)) = (PlayerId::new(2), PlayerId::new(4)) else {
        unreachable!("the test's player numbers");
    };
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, 9000));
    let now = Instant::now();
    let mut dashboard = Dashboard::new(now);
    let link = LinkReport {
        elapsed: Duration::from_secs(10),
        sent: Traffic::default(),
        received: Traffic::default(),
        losses: Losses::default(),
        round_trips: Timings::default(),
        gaps: Timings::default(),
    };
    let hit = Event::Hit {
        attacker: peach,
        target: luigi,
        kind: HitKind::Punch,
    };
    dashboard.apply(&Event::Joined(luigi, address), now);
    dashboard.apply(&Event::Joined(peach, address), now);
    dashboard.apply(&Event::Link(luigi, Box::new(link)), now);
    dashboard.note(Kind::Problem, "about nobody".to_owned(), now);
    dashboard.apply(&hit, now);
    // The game of the one session a test's events are of.
    let selected = Selected {
        seat: Seat {
            game: 0,
            player: luigi,
        },
        joined_at: Duration::ZERO,
    };
    assert_eq!(pick_activity(&dashboard, selected), [4, 0]);
    // Only the newest, however much there is.
    for _ in 0..=ACTIVITY {
        dashboard.apply(&hit, now);
    }
    let newest = pick_activity(&dashboard, selected);
    assert_eq!(newest.len(), ACTIVITY);
    assert_eq!(newest.first(), Some(&(dashboard.log().len() - 1)));
}
