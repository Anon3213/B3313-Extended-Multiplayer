//! The Server card: the server to join, from an invite, typed, recent, or this PC's own, and
//! the passwords to join it with.

use crate::app::Panel;
use crate::app::messages::ToastTone;
use crate::app::overview::{hint, label};
use crate::icons::{IconName, icon};
use crate::preferences::{SavedServer, server_parts};
use crate::text_input::TextInput;
use crate::theme::{MONO, Theme, scaled};
use crate::widgets::{Button, FocusRing as _, Tip, Tone, card, card_header, switch};
use b3313_protocol::invite::read_invite;
use b3313_protocol::secure::join_code;
use gpui::{AnyElement, Context, Div, Entity, div, prelude::*};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

/// One of the two passwords the Server card takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Secret {
    /// The session's, which lets a player in.
    Session,
    /// The host's, which makes the player who joins with it the host.
    Host,
}

impl Secret {
    /// The field's label, the id of its Show button, and what is said under it, if anything.
    const fn wording(self) -> (&'static str, &'static str, Option<&'static str>) {
        match self {
            Self::Session => ("Password", "show-play-password", None),
            Self::Host => (
                "Host password",
                "show-play-host-password",
                Some(
                    "Only if the server's owner gave you one: joining with it puts you in \
                     charge of the session, as its host. Most players leave this empty.",
                ),
            ),
        }
    }
}

/// A password's field, and whether it shows what is typed and not dots.
pub(super) struct SecretField {
    pub(super) input: Entity<TextInput>,
    shown: bool,
}

impl SecretField {
    /// A field holding `text`, as dots.
    pub(super) fn new(
        text: Option<&str>,
        placeholder: &'static str,
        cx: &mut Context<Panel>,
    ) -> Self {
        let input = cx.new(|cx| {
            let mut input = TextInput::new(cx, text.unwrap_or_default(), placeholder);
            input.set_masked(true, cx);
            input
        });
        Self {
            input,
            shown: false,
        }
    }

    /// Shows what is typed, or dots again.
    pub(super) fn show(&mut self, shown: bool, cx: &mut Context<Panel>) {
        self.shown = shown;
        self.input
            .update(cx, |input, cx| input.set_masked(!shown, cx));
    }
}

/// The passwords filled in for a server, and whether they were to be remembered.
#[derive(Clone)]
pub(super) struct Filled {
    place: String,
    session: String,
    host: String,
    remember: bool,
    /// Whether the fields were emptied for another address, and are to be filled again if it
    /// is typed back.
    emptied: bool,
}

/// What a change of the address does to the password fields filled in for one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FieldsChange {
    Keep,
    /// Emptied, as the address leaves the one they were filled for.
    Empty,
    /// Filled again, the address being theirs again.
    Refill,
    /// Left to the player, who typed passwords of their own meanwhile.
    LetGo,
}

impl Filled {
    /// What the address now `typed` does to the fields, `any_typed` saying whether either
    /// holds something. They are emptied once, as the address leaves the one they were filled
    /// for: what the player types after that is theirs, for the server they are typing.
    fn on_address(&self, typed: &str, any_typed: bool) -> FieldsChange {
        match (self.place == typed, self.emptied) {
            (false, false) => FieldsChange::Empty,
            (true, true) if any_typed => FieldsChange::LetGo,
            (true, true) => FieldsChange::Refill,
            _ => FieldsChange::Keep,
        }
    }

    /// What `saved` fills in, if it keeps a password.
    pub(super) fn from_saved(saved: &SavedServer) -> Option<Self> {
        saved.keeps_a_password().then(|| Self {
            place: server_parts(&saved.address).0.to_owned(),
            session: saved.password.clone().unwrap_or_default(),
            host: saved.host_password.clone().unwrap_or_default(),
            remember: true,
            emptied: false,
        })
    }
}

impl Panel {
    /// Fills the fields from an invite on the clipboard.
    fn paste_invite(&mut self, cx: &mut Context<Self>) {
        let text = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .unwrap_or_default();
        let Some(invite) = read_invite(&text) else {
            self.show_toast(
                ToastTone::Error,
                "The clipboard holds no invite or server address".to_owned(),
            );
            cx.notify();
            return;
        };
        let password = invite.password.unwrap_or_default();
        self.fill_server(&invite.address, cx);
        // An invite carries no host password, and one typed for another server is not this
        // server's to be sent.
        self.fill_passwords(&password, "", cx);
        self.play.passwords_for = (!password.is_empty()).then(|| Filled {
            place: server_parts(&invite.address).0.to_owned(),
            session: password.clone(),
            host: String::new(),
            remember: self.play.remember_password,
            emptied: false,
        });
        let message = match (self.play.key.is_some(), password.is_empty()) {
            (true, true) => "Invite pasted, with the server's key",
            (true, false) => "Invite pasted, with the server's key and its password",
            (false, true) => "Invite pasted",
            (false, false) => "Invite pasted, with its password",
        };
        self.show_toast(ToastTone::Success, message.to_owned());
        cx.notify();
    }

    /// Fills the address field with where `server` is, and keeps its key, if it is written
    /// with one, beside the field and out of it.
    fn fill_server(&mut self, server: &str, cx: &mut Context<Self>) {
        let (place, key) = server_parts(server);
        self.play.key = key.map(|key| (place.to_owned(), key));
        self.play
            .address
            .update(cx, |input, cx| input.set_text(place, cx));
    }

    /// The server Join joins as the fields stand: the address in the field, and its key
    /// where that is known, so that it is that server which is joined and not whatever
    /// answers there now. The key is the one filled in with this address, from an invite
    /// or a recent server, or else the one kept from having joined there before; an invite's
    /// comes first, as it is how a server that was set up anew is joined again.
    pub(super) fn server_to_join(&self, cx: &Context<Self>) -> String {
        let typed = self.play.address.read(cx).text().trim().to_owned();
        match &self.play.key {
            Some((place, key)) if *place == typed => join_code(&typed, key),
            _ => {
                let kept = self.preferences.server_with_its_key(&typed);
                kept.map(str::to_owned).unwrap_or(typed)
            }
        }
    }

    /// Puts the session's password and the host's in their fields, in place of what they held.
    fn fill_passwords(&self, session: &str, host: &str, cx: &mut Context<Self>) {
        for (secret, text) in [(Secret::Session, session), (Secret::Host, host)] {
            let input = &self.play.secret(secret).input;
            input.update(cx, |input, cx| input.set_text(text, cx));
        }
    }

    /// Forgets the passwords kept for the server in the field and the one joined, at once and
    /// not at the next join, which may never come, nor when joining again saves them anew.
    fn forget_kept_passwords(&mut self, cx: &Context<Self>) {
        self.play.kept_passwords = None;
        let typed = self.play.address.read(cx).text().trim().to_owned();
        self.preferences.forget_passwords(&typed);
        // The server of the session the player is in, not one joined before it.
        if self.play.bridge.is_some() {
            let joined = self.play.server.clone();
            self.preferences.forget_passwords(&joined);
        }
        self.save_preferences();
    }

    /// Empties the password fields if they were filled in for another server than `typed`, and
    /// fills them again when it is that server's address again, unless the player has typed
    /// passwords of their own meanwhile.
    pub(super) fn forget_passwords_unless_for(&mut self, typed: &str, cx: &mut Context<Self>) {
        let Some(filled) = self.play.passwords_for.clone() else {
            return;
        };
        let typed_in =
            |this: &Self, secret| !this.play.secret(secret).input.read(cx).text().is_empty();
        let any_typed = typed_in(self, Secret::Session) || typed_in(self, Secret::Host);
        match filled.on_address(typed, any_typed) {
            FieldsChange::Keep => {}
            FieldsChange::Empty => {
                self.fill_passwords("", "", cx);
                self.play.remember_password = false;
                if let Some(kept) = &mut self.play.passwords_for {
                    kept.emptied = true;
                }
            }
            FieldsChange::Refill => {
                self.fill_passwords(&filled.session, &filled.host, cx);
                self.play.remember_password = filled.remember;
                if let Some(kept) = &mut self.play.passwords_for {
                    kept.emptied = false;
                }
            }
            FieldsChange::LetGo => self.play.passwords_for = None,
        }
    }

    /// Fills the fields from a recent server.
    fn use_saved_server(&mut self, saved: &SavedServer, cx: &mut Context<Self>) {
        self.fill_server(&saved.address, cx);
        self.fill_passwords(
            saved.password.as_deref().unwrap_or_default(),
            saved.host_password.as_deref().unwrap_or_default(),
            cx,
        );
        self.play.passwords_for = Filled::from_saved(saved);
        self.play.remember_password = saved.keeps_a_password();
        // Left open once the field is emptied by hand, so it does not fold under the cursor.
        self.play.advanced_open |= saved.host_password.is_some();
        cx.notify();
    }

    /// The server to join: from an invite, typed, or recent.
    pub(super) fn render_server_card(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        card(theme)
            .p_5()
            .gap_4()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_3()
                    .child(div().flex_1().min_w(scaled(240.)).child(card_header(
                        theme,
                        "Server",
                        Some("Copy the invite you were sent, then paste it here."),
                    )))
                    .child(Self::paste_invite_button(false, cx)),
            )
            .child(self.server_fields(theme, cx))
            .into_any_element()
    }

    /// Fills the server's fields from the invite on the clipboard; `small` beside a panel's
    /// heading on the Overview.
    pub(in crate::app) fn paste_invite_button(small: bool, cx: &mut Context<Self>) -> AnyElement {
        let button = Button::new("paste-invite", "Paste invite")
            .icon(IconName::Copy)
            .tone(Tone::Primary)
            .tooltip("Fills in the address and password from the invite you copied")
            .on_click(cx.listener(|this, _, _, cx| this.paste_invite(cx)));
        if small { button.small() } else { button }.into_any_element()
    }

    /// One of the server's two passwords: its label, its field with the button that shows
    /// what is typed, and what is said under it.
    fn secret_field(&self, theme: &Theme, secret: Secret, cx: &mut Context<Self>) -> Div {
        let (title, show_id, about) = secret.wording();
        let field = self.play.secret(secret);
        let show = Button::new(show_id, if field.shown { "Hide" } else { "Show" })
            .tone(Tone::Quiet)
            .small()
            .enabled(!self.preferences.streamer_mode)
            .tooltip(if self.preferences.streamer_mode {
                "Streamer mode keeps the password hidden"
            } else {
                "Shows or hides the password"
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                let field = this.play.secret_mut(secret);
                field.show(!field.shown, cx);
                cx.notify();
            }));
        div()
            .flex()
            .flex_col()
            .gap_1p5()
            .flex_1()
            .min_w(scaled(240.))
            .child(label(theme, title))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().child(field.input.clone()))
                    .child(show),
            )
            .children(about.map(|about| hint(theme, about)))
    }

    /// The server's address and passwords, whether the passwords are kept, and recent servers.
    pub(in crate::app) fn server_fields(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let key_known = server_parts(&self.server_to_join(cx)).1.is_some();
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_4()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .flex_1()
                            .min_w(scaled(240.))
                            .child(label(theme, "Server address"))
                            .child(div().font_family(MONO).child(self.play.address.clone()))
                            .when(key_known, |field| {
                                field.child(hint(
                                    theme,
                                    "This server's key is known, so only that server is \
                                     joined, whoever answers at this address.",
                                ))
                            }),
                    )
                    .child(self.secret_field(theme, Secret::Session, cx)),
            )
            .child(switch(
                theme,
                "remember-password",
                "Remember the password for this server",
                "Saved with your preferences in plain text, and the host password with it if \
                 you gave one, so only on a PC you trust. A padlock then marks this server \
                 under Recent. Off, you paste it each time.",
                self.play.remember_password,
                cx.listener(|this, _, _, cx| {
                    this.play.remember_password = !this.play.remember_password;
                    let remember = this.play.remember_password;
                    // Only while the fields hold what was filled: emptied, they are another
                    // address's now, and the switch is about that one.
                    if let Some(filled) = this.play.passwords_for.as_mut().filter(|f| !f.emptied) {
                        filled.remember = remember;
                    }
                    if !remember {
                        this.forget_kept_passwords(cx);
                    }
                    cx.notify();
                }),
            ))
            .child(self.render_advanced(theme, cx))
            .children(self.render_own_server(theme, cx))
            .children(self.render_saved_servers(theme, cx))
    }

    /// While the panel runs a server, a chip that fills in all that joining it takes, for
    /// whoever hosts and plays from this PC.
    fn render_own_server(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let running = self.running.as_ref()?;
        let address = own_server_address(running.server.address()).to_string();
        let code = join_code(&address, &running.server.key());
        let filled = Filled {
            place: address,
            session: running.config.password.clone(),
            host: running.server.host_password().to_owned(),
            remember: false,
            emptied: false,
        };
        let accent = theme.accent;
        let chip = div()
            .id("own-server")
            .tip(
                "Fills in the server this panel runs: its address on this PC, its key and its \
                 password, and its host password, so you join it as its host",
                cx,
            )
            .flex()
            .items_center()
            .gap_2()
            .h(scaled(30.))
            .px_3()
            .rounded_full()
            .border_1()
            .border_color(theme.border)
            .tab_index(0)
            .cursor_pointer()
            .hover(|style| style.bg(theme.hover))
            .focus_ring(move |style| style.border_color(accent))
            .on_click(cx.listener(move |this, _, _, cx| this.use_own_server(&code, &filled, cx)))
            .child(icon(IconName::Server, 13., theme.text_muted))
            .child(div().text_size(scaled(13.)).child("This PC's server"));
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(label(theme, "Your server"))
                .child(div().flex().child(chip))
                .into_any_element(),
        )
    }

    /// Fills the fields with the panel's own server, as `code` and the passwords `filled` holds.
    fn use_own_server(&mut self, code: &str, filled: &Filled, cx: &mut Context<Self>) {
        self.fill_server(code, cx);
        self.fill_passwords(&filled.session, &filled.host, cx);
        self.play.passwords_for = Some(Filled {
            remember: self.play.remember_password,
            ..filled.clone()
        });
        self.play.advanced_open |= !filled.host.is_empty();
        cx.notify();
    }

    /// The host password, folded away under "Advanced", as most players have none. It is
    /// open whenever the field holds something, as after a recent server filled it in: what
    /// Join would send to a server is never out of sight.
    fn render_advanced(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let is_filled = !self.play.host_password.input.read(cx).text().is_empty();
        let is_open = self.play.advanced_open || is_filled;
        let toggle = Button::new("play-advanced", "Advanced")
            .small()
            .tone(Tone::Quiet)
            .icon(if is_open {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .enabled(!is_filled)
            .tooltip(if is_filled {
                "Stays open while a host password is filled in"
            } else {
                "The host password, for a server whose owner gave you one"
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.play.advanced_open = !this.play.advanced_open;
                cx.notify();
            }));
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().flex().child(toggle))
            .when(is_open, |advanced| {
                advanced.child(
                    div()
                        .flex()
                        .child(self.secret_field(theme, Secret::Host, cx)),
                )
            })
    }

    /// Servers joined before, to fill in with a click, or forget.
    fn render_saved_servers(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.preferences.servers.is_empty() {
            return None;
        }
        let chips: Vec<AnyElement> = self
            .preferences
            .servers
            .iter()
            .enumerate()
            .map(|(index, saved)| self.saved_server_chip(theme, index, saved, cx))
            .collect();
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(label(theme, "Recent"))
                .child(div().flex().flex_wrap().gap_2().children(chips))
                .into_any_element(),
        )
    }

    /// One recent server: its address, a padlock if its password is kept, and a way to
    /// forget it. That its key is known is said by its tooltip alone: it is so of every
    /// server joined since servers had keys, and a mark on every chip marks nothing.
    fn saved_server_chip(
        &self,
        theme: &Theme,
        index: usize,
        saved: &SavedServer,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let accent = theme.accent;
        let fill = saved.clone();
        let forget = saved.address.clone();
        let (place, key) = server_parts(&saved.address);
        let tip = saved_server_tip(saved, key.is_some());
        let forget_button = div()
            .id(("forget-server", index))
            .tip("Forgets this server, and what is saved with it", cx)
            .flex()
            .items_center()
            .justify_center()
            .size(scaled(22.))
            .rounded_full()
            .border_1()
            .border_color(gpui::transparent_black())
            .tab_index(0)
            .cursor_pointer()
            .hover(|style| style.bg(theme.surface_sunken))
            .focus_ring(move |style| style.border_color(accent))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.preferences.forget_server(&forget);
                // Its key is forgotten with it, where the address is still in the field: the
                // next Join there is to whatever answers, which is what forgetting is for.
                let place = server_parts(&forget).0;
                if this
                    .play
                    .key
                    .as_ref()
                    .is_some_and(|(kept, _)| kept == place)
                {
                    this.play.key = None;
                }
                this.save_preferences();
                cx.notify();
            }))
            .child(icon(IconName::X, 12., theme.text_muted));
        div()
            .id(("saved-server", index))
            .tip(tip, cx)
            .flex()
            .items_center()
            .gap_2()
            .h(scaled(30.))
            .pl_3()
            .pr_1()
            .rounded_full()
            .border_1()
            .border_color(theme.border)
            .tab_index(0)
            .cursor_pointer()
            .hover(|style| style.bg(theme.hover))
            .focus_ring(move |style| style.border_color(accent))
            .on_click(cx.listener(move |this, _, _, cx| this.use_saved_server(&fill, cx)))
            .child(
                div()
                    .font_family(MONO)
                    .text_size(scaled(13.))
                    .child(self.shown_text(place)),
            )
            // The size and color of the chip's other mark, the X that forgets it.
            .when(saved.keeps_a_password(), |chip| {
                chip.child(icon(IconName::Lock, 12., theme.text_muted))
            })
            .child(forget_button)
            .into_any_element()
    }
}

/// What selecting a recent server does, for whoever points at it: which of its passwords come
/// with it, and, if its key is known, what that means.
fn saved_server_tip(saved: &SavedServer, key_known: bool) -> String {
    let fills = match (saved.password.is_some(), saved.host_password.is_some()) {
        (true, true) => "Fills in this server, its saved password and its saved host password",
        (true, false) => "Fills in this server and its saved password",
        (false, true) => "Fills in this server and its saved host password",
        (false, false) => "Fills in this server",
    };
    if key_known {
        format!(
            "{fills}. Its key is known, so only this server is joined, wherever its address \
             leads"
        )
    } else {
        fills.to_owned()
    }
}

/// Where this PC's player reaches the server the panel runs, which `listening` on: on this PC,
/// at the address it listens on, or at this PC's own for one that listens on every address.
fn own_server_address(listening: SocketAddr) -> SocketAddr {
    let ip = match listening.ip() {
        IpAddr::V4(ip) if ip.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(ip) if ip.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
        ip => ip,
    };
    SocketAddr::new(ip, listening.port())
}

#[cfg(test)]
mod tests {
    use super::{FieldsChange, Filled, own_server_address};

    #[test]
    fn filled_passwords_leave_once_with_their_address_and_come_back_with_it() {
        let mut filled = Filled {
            place: "a:1".to_owned(),
            session: "in".to_owned(),
            host: "crown".to_owned(),
            remember: true,
            emptied: false,
        };
        // Typed over, the same address: nothing happens.
        assert_eq!(filled.on_address("a:1", true), FieldsChange::Keep);
        // A letter away: emptied, once; what is typed after that is the player's.
        assert_eq!(filled.on_address("a:12", true), FieldsChange::Empty);
        filled.emptied = true;
        assert_eq!(filled.on_address("b:2", true), FieldsChange::Keep);
        assert_eq!(filled.on_address("b:23", false), FieldsChange::Keep);
        // Back, with nothing typed in the fields: filled again.
        assert_eq!(filled.on_address("a:1", false), FieldsChange::Refill);
        // Back, with passwords the player typed: theirs stand.
        assert_eq!(filled.on_address("a:1", true), FieldsChange::LetGo);
    }

    #[test]
    fn this_pcs_server_is_joined_on_this_pc_where_it_listens() {
        let reached = |listening: &str| {
            listening
                .parse()
                .map(|listening| own_server_address(listening).to_string())
        };
        // Listening everywhere: reached on this PC itself, with its port.
        assert_eq!(reached("0.0.0.0:41313"), Ok("127.0.0.1:41313".to_owned()));
        assert_eq!(reached("[::]:41313"), Ok("[::1]:41313".to_owned()));
        // On one address alone: there, where nothing else would answer.
        assert_eq!(reached("127.0.0.1:5000"), Ok("127.0.0.1:5000".to_owned()));
        assert_eq!(
            reached("192.168.1.20:41313"),
            Ok("192.168.1.20:41313".to_owned())
        );
    }
}
