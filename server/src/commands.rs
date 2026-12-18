//! Every command of the chat in one table: its words, what follows them, and who may give it.
//!
//! The chat reads a line by the table, a session checks a player's role against it, and the
//! console and the panel's Server chat take from it the words they share with the chat. So a
//! new command is a row here, with what carries it out in `Session` and, if the server's
//! owner has it too, in `serve`; the help that names it is checked against the table by a
//! test.

use crate::console::Command;
use crate::hide_and_seek::Start;
use crate::people::{ChatCommand, Target};
use crate::{hunt, race, tag, timer, where_am_i};
use b3313_protocol::{GameSettings, PlayerId, Role, Setting, rules};

/// Who may give a command in the chat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum May {
    Anyone,
    /// The host and the moderators.
    Moderators,
    Host,
}

impl May {
    #[must_use]
    pub fn allows(self, role: Role) -> bool {
        match self {
            Self::Anyone => true,
            Self::Moderators => role.moderates(),
            Self::Host => role == Role::Host,
        }
    }
}

/// Who may give a command, and what a player who may not is told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rule {
    pub may: May,
    pub refusal: &'static str,
}

const fn only(may: May, refusal: &'static str) -> Rule {
    Rule { may, refusal }
}

const ANYONE: Rule = only(May::Anyone, "");
const REMOVERS: Rule = only(
    May::Moderators,
    "Only the host and moderators can remove a player.",
);
const APPOINTER: Rule = only(May::Host, "Only the host can appoint or remove moderators.");
const RULE_MAKER: Rule = only(
    May::Host,
    "Only the host can change what the session allows.",
);

/// What follows a command's word, and the command the line then is: in the chat, and at the
/// console, where the server's owner types the same word if the console has the command.
#[derive(Debug)]
enum Form {
    /// Nothing; anything after the word is refused, in the chat and at the console.
    Alone {
        chat: fn() -> ChatCommand,
        console: Option<fn() -> Command>,
    },
    /// A player: by name or number in the chat, by number at the console.
    Player {
        chat: fn(Target) -> ChatCommand,
        console: fn(PlayerId) -> Command,
    },
    /// Words of the player's own, or none.
    Text(fn(String) -> ChatCommand),
    /// One of the session's rules, by its word, in the chat and at the console alike.
    Rule {
        chat: fn(rules::Rule) -> ChatCommand,
        console: fn(rules::Rule) -> Command,
    },
    /// One of the game's settings and the word of its new value, the same in the chat and at
    /// the console.
    Setting {
        chat: fn(Setting, String) -> ChatCommand,
        console: fn(Setting, String) -> Command,
    },
    /// A game to start, which reads what follows its word itself (`crate::mode`), the same
    /// in the chat and at the console.
    Game {
        chat: fn(&str) -> Result<ChatCommand, String>,
        console: fn(&str) -> Result<Command, String>,
    },
    /// What to do with the session's timer, the same in the chat and at the console: the
    /// word alone asks what it reads, which anyone may, whatever the command's rule says of
    /// the rest.
    Timer {
        chat: fn(timer::Order) -> ChatCommand,
        console: fn(timer::Order) -> Command,
    },
}

#[derive(Debug)]
struct Word {
    /// The command's word first, then any others that mean the same.
    names: &'static [&'static str],
    rule: Rule,
    form: Form,
}

const fn of_a_player(
    name: &'static [&'static str],
    rule: Rule,
    chat: fn(Target) -> ChatCommand,
    console: fn(PlayerId) -> Command,
) -> Word {
    Word {
        names: name,
        rule,
        form: Form::Player { chat, console },
    }
}

const fn of_a_rule(
    name: &'static [&'static str],
    chat: fn(rules::Rule) -> ChatCommand,
    console: fn(rules::Rule) -> Command,
) -> Word {
    Word {
        names: name,
        rule: RULE_MAKER,
        form: Form::Rule { chat, console },
    }
}

/// Who starts and ends a game, as who changes the rules: the host.
const GAME_MASTER: Rule = only(May::Host, "Only the host can start or end a game.");

static WORDS: [Word; 23] = [
    Word {
        names: &["help"],
        rule: ANYONE,
        // The console answers anything it does not know with its own help.
        form: Form::Alone {
            chat: || ChatCommand::Help,
            console: None,
        },
    },
    Word {
        names: &["list"],
        rule: ANYONE,
        form: Form::Alone {
            chat: || ChatCommand::List,
            console: Some(|| Command::List),
        },
    },
    of_a_player(&["kick"], REMOVERS, ChatCommand::Kick, Command::Kick),
    of_a_player(&["ban"], REMOVERS, ChatCommand::Ban, Command::Ban),
    of_a_player(&["mod"], APPOINTER, ChatCommand::Mod, Command::Mod),
    of_a_player(&["unmod"], APPOINTER, ChatCommand::Unmod, Command::Unmod),
    of_a_player(
        &["host"],
        only(May::Host, "Only the host can pass the host's role on."),
        ChatCommand::Host,
        Command::Host,
    ),
    Word {
        names: &["color", "colour"],
        rule: ANYONE,
        form: Form::Text(ChatCommand::Color),
    },
    Word {
        names: &["name"],
        rule: ANYONE,
        form: Form::Text(ChatCommand::Name),
    },
    // What the session allows (`b3313_protocol::Rule`): told to anyone, changed by the host.
    Word {
        names: &["rules"],
        rule: ANYONE,
        // The console's `status` says them.
        form: Form::Alone {
            chat: || ChatCommand::Rules,
            console: None,
        },
    },
    of_a_rule(&["allow"], ChatCommand::Allow, Command::Allow),
    of_a_rule(&["forbid"], ChatCommand::Forbid, Command::Forbid),
    // How the game plays in the session (`b3313_protocol::Setting`): told to anyone, changed
    // by the host.
    Word {
        names: &["settings"],
        rule: ANYONE,
        form: Form::Alone {
            chat: || ChatCommand::Settings,
            console: Some(|| Command::Settings),
        },
    },
    Word {
        names: &["setting"],
        rule: only(
            May::Host,
            "Only the host can change how the game plays here.",
        ),
        form: Form::Setting {
            chat: ChatCommand::Setting,
            console: Command::Setting,
        },
    },
    // Not "/ping" at the console, whose owner has no place to mark.
    Word {
        names: &["ping", "mark"],
        rule: ANYONE,
        form: Form::Alone {
            chat: || ChatCommand::Ping,
            console: None,
        },
    },
    // The games a session plays (`crate::mode`): a word for each, and one that ends any.
    Word {
        names: &["hide"],
        rule: GAME_MASTER,
        form: Form::Game {
            chat: |words| Start::parse(words).map(ChatCommand::Hide),
            console: |words| Start::parse(words).map(Command::Hide),
        },
    },
    Word {
        names: &["race"],
        rule: GAME_MASTER,
        form: Form::Game {
            chat: |words| race::Start::parse(words).map(ChatCommand::Race),
            console: |words| race::Start::parse(words).map(Command::Race),
        },
    },
    Word {
        names: &["hunt"],
        rule: GAME_MASTER,
        form: Form::Game {
            chat: |words| hunt::Start::parse(words).map(ChatCommand::Hunt),
            console: |words| hunt::Start::parse(words).map(Command::Hunt),
        },
    },
    Word {
        names: &["whereami"],
        rule: GAME_MASTER,
        form: Form::Game {
            chat: |words| where_am_i::Start::parse(words).map(ChatCommand::WhereAmI),
            console: |words| where_am_i::Start::parse(words).map(Command::WhereAmI),
        },
    },
    Word {
        names: &["tag"],
        rule: GAME_MASTER,
        form: Form::Game {
            chat: |words| tag::Start::parse(words).map(ChatCommand::Tag),
            console: |words| tag::Start::parse(words).map(Command::Tag),
        },
    },
    Word {
        names: &["timer"],
        rule: only(
            May::Host,
            "Only the host can start, stop or reset the timer.",
        ),
        form: Form::Timer {
            chat: ChatCommand::Timer,
            console: Command::Timer,
        },
    },
    Word {
        names: &["endgame"],
        rule: GAME_MASTER,
        form: Form::Alone {
            chat: || ChatCommand::EndGame,
            console: Some(|| Command::EndGame),
        },
    },
    // Not "stop", which a player's own bridge takes for stopping a /warp, /goto or /follow:
    // typed at the console, it would end the session for everyone instead.
    Word {
        names: &["end"],
        rule: only(May::Host, "Only the host can end the session."),
        form: Form::Alone {
            chat: || ChatCommand::End,
            console: Some(|| Command::End),
        },
    },
];

/// The command of a word, whatever the case of its letters, as a player's bridge reads its own.
fn word(name: &str) -> Option<&'static Word> {
    WORDS.iter().find(|word| {
        word.names
            .iter()
            .any(|known| known.eq_ignore_ascii_case(name))
    })
}

/// Reads a chat message that starts with `/`: the command it is, and who may give it.
///
/// # Errors
/// Fails, with a line for the player who typed it, on anything that is not a command.
pub fn read(text: &str) -> Result<(ChatCommand, Rule), String> {
    let text = text.strip_prefix('/').unwrap_or(text);
    let (name, rest) = text.split_once(' ').unwrap_or((text, ""));
    let rest = rest.trim();
    let Some(word) = word(name) else {
        return Err(format!("/{name} is not a command; /help lists them."));
    };
    let command = match word.form {
        // Refused, as the console refuses it: words after it may mean another command, and
        // "/end game" ends the session where the game was meant.
        Form::Alone { .. } if !rest.is_empty() => {
            return Err(if word.names.first() == Some(&"end") {
                format!(
                    "/{name} ends the session and takes nothing after it; /endgame ends a game."
                )
            } else {
                format!("/{name} takes nothing after it.")
            });
        }
        Form::Alone { chat, .. } => chat(),
        Form::Player { .. } if rest.is_empty() => {
            return Err(format!(
                "/{name} needs a player: a number from /list, or a name."
            ));
        }
        Form::Player { chat, .. } => chat(Target::named(rest)),
        Form::Text(chat) => chat(rest.to_owned()),
        Form::Rule { chat, .. } => chat(rule_named(&format!("/{name}"), rest)?),
        Form::Setting { chat, .. } => {
            let (setting, value) = setting_named(&format!("/{name}"), rest)?;
            chat(setting, value)
        }
        Form::Game { chat, .. } => chat(rest)?,
        Form::Timer { chat, .. } => match timer::Order::parse(rest)? {
            timer::Order::Tell => return Ok((chat(timer::Order::Tell), ANYONE)),
            order => chat(order),
        },
    };
    Ok((command, word.rule))
}

/// The rule `typed` names after the command `command`.
///
/// # Errors
/// Fails, with a line for whoever typed it, if it names none.
pub(crate) fn rule_named(command: &str, typed: &str) -> Result<rules::Rule, String> {
    let words: Vec<&str> = rules::Rule::ALL.iter().map(|rule| rule.word()).collect();
    let words = crate::rules::listed(&words, "or");
    if typed.is_empty() {
        return Err(format!("{command} needs a rule: {words}."));
    }
    rules::Rule::named(typed)
        .ok_or_else(|| format!("There is no rule {typed}; the rules are {words}."))
}

/// The setting and its value that `typed` names after the command `command`.
///
/// # Errors
/// Fails, with a line for whoever typed it, if it names no setting, or a value the setting does
/// not take.
pub(crate) fn setting_named(command: &str, typed: &str) -> Result<(Setting, String), String> {
    let words: Vec<&str> = Setting::ALL.iter().map(|setting| setting.word()).collect();
    let words = crate::rules::listed(&words, "or");
    let (name, value) = typed.split_once(' ').unwrap_or((typed, ""));
    if name.is_empty() {
        return Err(format!("{command} needs a setting: {words}."));
    }
    let setting = Setting::named(name)
        .ok_or_else(|| format!("There is no setting {name}; the settings are {words}."))?;
    let value = value.trim();
    if GameSettings::DEFAULT.with(setting, value).is_none() {
        return Err(format!(
            "{command} {} needs a value: {}.",
            setting.word(),
            setting.values()
        ));
    }
    Ok((setting, value.to_ascii_lowercase()))
}

/// A word of the chat as the console takes it.
#[derive(Clone, Copy, Debug)]
pub(crate) enum AtConsole {
    Alone(fn() -> Command),
    Player(fn(PlayerId) -> Command),
    Rule(fn(rules::Rule) -> Command),
    Setting(fn(Setting, String) -> Command),
    Game(fn(&str) -> Result<Command, String>),
    Timer(fn(timer::Order) -> Command),
}

/// What the console makes of a word it shares with the chat, if it has that command.
pub(crate) fn at_console(name: &str) -> Option<AtConsole> {
    match word(name)?.form {
        Form::Alone { console, .. } => console.map(AtConsole::Alone),
        Form::Player { console, .. } => Some(AtConsole::Player(console)),
        Form::Rule { console, .. } => Some(AtConsole::Rule(console)),
        Form::Setting { console, .. } => Some(AtConsole::Setting(console)),
        Form::Game { console, .. } => Some(AtConsole::Game(console)),
        Form::Timer { console, .. } => Some(AtConsole::Timer(console)),
        Form::Text(_) => None,
    }
}

/// Whether the command of this word, given without its slash, is followed by a player: one
/// the panel's Server chat may name by name, as the players' chat does.
#[must_use]
pub fn names_a_player(name: &str) -> bool {
    word(name).is_some_and(|word| matches!(word.form, Form::Player { .. }))
}

#[cfg(test)]
mod tests {
    use super::{Form, May, WORDS, names_a_player, read};
    use crate::console::{self, Command};
    use crate::hide_and_seek::Start;
    use crate::people::{ChatCommand, Target, help};
    use b3313_protocol::commands::SERVER_COMMANDS;
    use b3313_protocol::{Role, Rule, Setting};
    use std::time::Duration;

    #[test]
    fn a_commands_other_words_mean_the_same() {
        assert_eq!(read("/colour red"), read("/color red"));
        // `/stop` is the bridge's own, which stops travel; the server knows no such command.
        assert!(read("/stop").is_err());
        let color = read("/color  Dark Green ").map(|(command, _)| command);
        assert_eq!(color, Ok(ChatCommand::Color("Dark Green".to_owned())));
    }

    /// A player's bridge reads its own commands in any case, so "/Warp" works: so must
    /// "/Kick", and at the console "LIST".
    #[test]
    fn command_words_are_read_in_any_case() {
        assert_eq!(read("/Kick Luigi"), read("/kick Luigi"));
        assert_eq!(read("/HELP"), read("/help"));
        assert_eq!(read("/COLOUR red"), read("/color red"));
        assert!(names_a_player("BAN"));
        assert_eq!(Command::parse("LIST"), Ok(Command::List));
        assert_eq!(Command::parse("/Kick 3"), Command::parse("kick 3"));
        assert_eq!(Command::parse("Status"), Ok(Command::Status));
        assert_eq!(Command::parse("Ban 3"), Command::parse("ban 3"));
        assert_eq!(Command::parse("SAY Hello"), Command::parse("say Hello"));
        assert!(Command::parse("SAY Hello").is_ok());
    }

    #[test]
    fn each_command_says_who_may_give_it() {
        let may = |line: &str, role: Role| read(line).is_ok_and(|(_, rule)| rule.may.allows(role));
        for line in ["/help", "/list", "/color"] {
            assert!(may(line, Role::Player), "{line}");
        }
        for line in ["/kick 1", "/ban 1"] {
            assert!(!may(line, Role::Player), "{line}");
            assert!(may(line, Role::Moderator), "{line}");
            assert!(may(line, Role::Host), "{line}");
        }
        for line in ["/rules", "/ping", "/mark"] {
            assert!(may(line, Role::Player), "{line}");
        }
        for line in [
            "/mod 1",
            "/unmod 1",
            "/host 1",
            "/end",
            "/allow warps",
            "/forbid bots",
            "/hide",
            "/race",
            "/hunt",
            "/whereami",
            "/tag",
            "/endgame",
        ] {
            assert!(!may(line, Role::Moderator), "{line}");
            assert!(may(line, Role::Host), "{line}");
        }
        // Whoever may not is told why; nobody is refused what anyone may do.
        for word in &WORDS {
            let is_open = word.rule.may == May::Anyone;
            assert_eq!(word.rule.refusal.is_empty(), is_open, "{:?}", word.names);
        }
    }

    #[test]
    fn a_command_that_takes_a_player_takes_one_everywhere() {
        for name in ["kick", "ban", "mod", "unmod", "host"] {
            assert!(names_a_player(name), "{name}");
            // In the chat by name or number, and never without one.
            let named = read(&format!("/{name} Luigi the Second")).map(|(command, _)| command);
            assert!(format!("{named:?}").contains("Luigi the Second"), "{name}");
            let numbered = format!("{:?}", read(&format!("/{name} 3")));
            assert!(numbered.contains(&format!("{:?}", Target::Number(3))));
            assert!(read(&format!("/{name}")).is_err_and(|why| why.contains("needs a player")));
            // At the console by number.
            assert!(
                console::Command::parse(&format!("{name} 3")).is_ok(),
                "{name}"
            );
        }
        for name in ["list", "end", "color", "help", "say", "dance", ""] {
            assert!(!names_a_player(name), "{name}");
        }
    }

    /// A rule is named by its word in the chat and at the console alike, and a command that
    /// takes one says which there are when it is given none, or another word.
    #[test]
    fn a_command_of_a_rule_takes_a_rules_word_everywhere() {
        for rule in Rule::ALL {
            let word = rule.word().to_uppercase();
            let allow = read(&format!("/allow {word}")).map(|(command, _)| command);
            assert_eq!(allow, Ok(ChatCommand::Allow(rule)));
            let forbid = read(&format!("/Forbid {}", rule.word())).map(|(command, _)| command);
            assert_eq!(forbid, Ok(ChatCommand::Forbid(rule)));
            let typed = format!("forbid {}", rule.word());
            assert_eq!(Command::parse(&typed), Ok(Command::Forbid(rule)));
            assert_eq!(
                Command::parse(&format!("/allow {word}")),
                Ok(Command::Allow(rule))
            );
            assert!(!names_a_player("forbid"));
        }
        // A word that names no rule is told every rule's.
        let names_every_rule = |why: &str| Rule::ALL.iter().all(|rule| why.contains(rule.word()));
        for line in ["/forbid", "/allow dancing"] {
            let why = read(line).err().unwrap_or_default();
            assert!(names_every_rule(&why), "{line}: {why}");
        }
        let why = Command::parse("forbid dancing").err().unwrap_or_default();
        assert!(names_every_rule(&why), "{why}");
        // The ping's other word means the same.
        assert_eq!(read("/mark"), read("/ping"));
    }

    /// `/hide` takes a seeker by name or number and its two times by their units, in any
    /// order and in the chat and at the console alike; a time out of its range, or given
    /// twice, is refused with why.
    #[test]
    fn hide_takes_a_seeker_and_its_times_in_any_order_and_refuses_what_is_out_of_range() {
        let start = |seeker: Option<Target>, hiding: u64, minutes: u64| Start {
            seeker,
            hiding: Duration::from_secs(hiding),
            seeking: Duration::from_secs(minutes * 60),
        };
        let chat = |line: &str| read(line).map(|(command, _)| command);
        assert_eq!(chat("/hide"), Ok(ChatCommand::Hide(start(None, 30, 3))));
        let luigi = Some(Target::Name("Big Luigi".to_owned()));
        assert_eq!(
            chat("/HIDE 45S Big Luigi 8m"),
            Ok(ChatCommand::Hide(start(luigi, 45, 8)))
        );
        assert_eq!(
            chat("/hide 3 2m"),
            Ok(ChatCommand::Hide(start(Some(Target::Number(3)), 30, 2)))
        );
        assert_eq!(
            Command::parse("hide 3 20s"),
            Ok(Command::Hide(start(Some(Target::Number(3)), 20, 3)))
        );
        assert_eq!(Command::parse("endgame"), Ok(Command::EndGame));
        assert_eq!(chat("/endgame"), Ok(ChatCommand::EndGame));
        for (line, why) in [
            ("/hide 5s", "10 to 120 seconds"),
            ("/hide 121s", "10 to 120 seconds"),
            ("/hide 0m", "1 to 30 minutes"),
            ("/hide 31m", "1 to 30 minutes"),
            ("/hide 99999999999999999999s", "10 to 120 seconds"),
            ("/hide 20s 30s", "one hiding time"),
        ] {
            let said = chat(line).err().unwrap_or_default();
            assert!(said.contains(why), "{line}: {said}");
        }
        assert!(
            !names_a_player("hide"),
            "the console reads its names itself"
        );
    }

    /// Anyone may ask what the timer reads; only the host may change it, in the chat, and the
    /// server's owner at the console, where the words are the same.
    #[test]
    fn anyone_reads_the_timer_and_only_the_host_changes_it() {
        use crate::timer::Order;
        let may = |line: &str, role: Role| read(line).is_ok_and(|(_, rule)| rule.may.allows(role));
        assert!(may("/timer", Role::Player));
        assert!(may("/TIMER ", Role::Player));
        for line in ["/timer start", "/timer stop", "/timer Reset"] {
            assert!(!may(line, Role::Moderator), "{line}");
            assert!(may(line, Role::Host), "{line}");
        }
        let refused = read("/timer stop").map(|(_, rule)| rule.refusal);
        assert!(refused.is_ok_and(|why| why.contains("Only the host")));
        assert_eq!(
            read("/timer reset").map(|(command, _)| command),
            Ok(ChatCommand::Timer(Order::Reset))
        );
        assert!(read("/timer later").is_err());
        assert_eq!(Command::parse("timer"), Ok(Command::Timer(Order::Tell)));
        assert_eq!(
            Command::parse("/timer STOP"),
            Ok(Command::Timer(Order::Stop))
        );
        assert!(Command::parse("timer later").is_err());
    }

    /// A command that takes nothing refuses words after it, which may mean another command:
    /// "/end game" would otherwise end the session where the game was meant.
    #[test]
    fn a_command_that_takes_nothing_refuses_words_after_it() {
        let why = read("/END game").err().unwrap_or_default();
        assert!(why.contains("/endgame"), "{why}");
        assert!(why.len() <= 100, "{why}");
        for word in &WORDS {
            if let Form::Alone { chat, .. } = word.form {
                for name in word.names {
                    let alone = read(&format!("/{name} ")).map(|(command, _)| command);
                    assert_eq!(alone, Ok(chat()), "/{name}");
                    let why = read(&format!("/{name} please")).err().unwrap_or_default();
                    assert!(why.contains("nothing after it"), "/{name}: {why}");
                }
            }
        }
    }

    #[test]
    fn the_console_has_the_chats_words_but_for_help_and_color() {
        assert_eq!(Command::parse("list"), Ok(Command::List));
        assert!(Command::parse("stop").is_err());
        // Its own help answers these, as anything it does not know.
        for line in ["help", "color red", "list 3", "kick", "kick 1 2"] {
            assert_eq!(Command::parse(line), Err(console::help()), "{line}");
        }
    }

    #[test]
    fn the_protocols_list_of_commands_is_this_table() {
        let shared: Vec<&[&str]> = SERVER_COMMANDS.iter().map(|each| each.names).collect();
        let table: Vec<&[&str]> = WORDS.iter().map(|word| word.names).collect();
        assert_eq!(shared, table);
        for each in SERVER_COMMANDS {
            assert!(!each.about.is_empty(), "{:?}", each.names);
        }
    }

    #[test]
    fn the_help_names_every_command_there_is() {
        let host_help = help(Role::Host).join(" ");
        for word in &WORDS {
            let Some(&name) = word.names.first() else {
                unreachable!("every command has a word");
            };
            // The help is not listed in itself.
            if name != "help" {
                assert!(host_help.contains(&format!("/{name}")), "/{name}");
            }
            let at_console = match word.form {
                Form::Alone { console, .. } => console.is_some(),
                Form::Player { .. }
                | Form::Rule { .. }
                | Form::Setting { .. }
                | Form::Game { .. }
                | Form::Timer { .. } => true,
                Form::Text(_) => false,
            };
            if at_console {
                assert!(console::help().contains(name), "{name}");
            }
        }
    }

    #[test]
    fn a_setting_is_changed_by_the_host_alone_and_told_to_anyone() {
        let may = |line: &str, role: Role| read(line).is_ok_and(|(_, rule)| rule.may.allows(role));
        assert!(may("/settings", Role::Player));
        assert!(!may("/setting nametags no", Role::Moderator));
        assert!(may("/setting nametags no", Role::Host));
        assert_eq!(
            read("/Setting Knockback STRONG").map(|(command, _)| command),
            Ok(ChatCommand::Setting(
                Setting::Knockback,
                "strong".to_owned()
            ))
        );
        for line in [
            "/setting",
            "/setting dancing yes",
            "/setting knockback yes",
            "/setting bumping",
        ] {
            assert!(read(line).is_err(), "{line}");
        }
        assert_eq!(
            Command::parse("setting on_star stay"),
            Ok(Command::Setting(Setting::OnStar, "stay".to_owned()))
        );
        assert_eq!(Command::parse("settings"), Ok(Command::Settings));
        assert!(Command::parse("setting on_star").is_err());
    }
}
