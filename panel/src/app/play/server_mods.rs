//! The Lua mods a server offers to the recompiled game (`b3313_bridge::server_mods`): what the
//! player does with them, and their choice of those they were not asked about before.

use super::super::Panel;
use super::super::overview::hint;
use super::super::preferences_page::{choice, setting_row};
use crate::crash::Noted;
use crate::join::Notice;
use crate::theme::{Theme, scaled};
use crate::widgets::{Button, Tone, switch};
use b3313_bridge::server_mods::{Mine, OfferedMod, Taking};
use gpui::{AnyElement, Context, FontWeight, SharedString, div, prelude::*};

/// The mods the server offers that the player is asked about, and which are ticked to take.
#[derive(Debug)]
pub(in crate::app) struct ModsOffer {
    offered: Vec<OfferedMod>,
    ticked: Vec<bool>,
}

impl Panel {
    /// What the player does with the mods a server offers, beside the recompiled game, which
    /// alone runs them.
    pub(super) fn render_server_mods_choice(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let chosen = self.preferences.server_mods;
        let choices = [
            (
                Taking::Take,
                "Take",
                "Takes every mod a server offers, unasked",
            ),
            (
                Taking::Ask,
                "Ask",
                "Asks which to take of those not chosen before",
            ),
            (Taking::Never, "Never", "Takes none, and never asks"),
        ]
        .into_iter()
        .map(|(taking, label, tooltip)| {
            choice(
                SharedString::from(format!("server-mods-{}", taking.word())),
                label,
                taking == chosen,
                tooltip,
                cx.listener(move |this, _, _, cx| {
                    this.preferences.server_mods = taking;
                    this.save_preferences();
                    cx.notify();
                }),
            )
        });
        setting_row(
            theme,
            "Server's mods",
            "A server can offer its own Lua mods, so that everyone plays with the same ones. \
             Those taken run in the recompiled game for that session alone, beside your own, in \
             place of yours of the same name; they are kept in the panel's folder and never \
             touch your mods folder. Only Lua mods are offered, and they run with what your \
             own mods may do.",
            choices,
        )
    }

    /// Takes in what the session says of the mods the server offers.
    pub(super) fn note_server_mods(&mut self, notice: Notice) {
        match notice {
            Notice::ModsOffered(offered) => {
                let ticked = vec![true; offered.len()];
                self.play.mods_offer = Some(ModsOffer { offered, ticked });
                // The game waits on the player's choice.
                self.alert_due = true;
            }
            Notice::ModsFetching { done, of } => {
                self.play.mods_fetching = (done < of).then_some((done, of));
            }
            Notice::ModsTaken(taken) => {
                self.play.mods_fetching = None;
                let ids: Vec<&str> = taken.iter().map(|listing| listing.id.as_str()).collect();
                let count = i64::try_from(taken.len()).unwrap_or(i64::MAX);
                // The ids are the server owner's words, kept out of a crash report.
                let noted = Noted::fixed("The game runs the server's mods: ").then_number(count);
                let text = format!("The game runs the server's mods: {}", ids.join(", "));
                self.play.note(self.shown_text(&text), &noted);
            }
            Notice::ModsNotTaken(why) => {
                self.play.mods_fetching = None;
                let noted = Noted::fixed("The server's mods were not taken").then_length_of(&why);
                self.play
                    .note(self.shown_text(why.trim_end_matches('.')), &noted);
            }
            _ => {}
        }
    }

    /// Takes the mods ticked of those the server offers, or none, and remembers the choice of
    /// each, so that it is not asked about again.
    fn answer_mods_offer(&mut self, take_ticked: bool, cx: &mut Context<Self>) {
        let Some(offer) = self.play.mods_offer.take() else {
            return;
        };
        let mut chosen = Vec::new();
        for (offered, &ticked) in offer.offered.iter().zip(&offer.ticked) {
            let takes = take_ticked && ticked;
            self.preferences
                .mod_choices
                .insert(offered.listing.hash, takes);
            if takes {
                chosen.push(offered.listing.hash);
            }
        }
        self.save_preferences();
        if let Some(bridge) = &self.play.bridge {
            bridge.choose_mods(chosen);
        }
        cx.notify();
    }

    /// The mods the server offers, each to tick, while the game waits on the player's choice;
    /// or how far their download has come.
    pub(super) fn render_mods_offer(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if let Some((done, of)) = self.play.mods_fetching {
            let percent = done.saturating_mul(100) / of.max(1);
            let text = format!("Getting the server's mods: {percent}% of {} KB", of / 1024);
            return Some(hint(theme, &text).into_any_element());
        }
        let offer = self.play.mods_offer.as_ref()?;
        let rows = offer.offered.iter().zip(&offer.ticked).enumerate().map(
            |(index, (offered, &ticked))| {
                let listing = &offered.listing;
                let mine = match offered.mine {
                    Mine::Other => "In place of your own of this name",
                    Mine::None | Mine::Same => "New to you",
                };
                let size = (listing.size / 1024).max(1);
                let detail = if listing.description.is_empty() {
                    format!("{mine}. {size} KB.")
                } else {
                    format!("{}\n{mine}. {size} KB.", listing.description)
                };
                let title = if listing.name.is_empty() {
                    &listing.id
                } else {
                    &listing.name
                };
                switch(
                    theme,
                    SharedString::from(format!("server-mod-{index}")),
                    &self.shown_text(title),
                    &self.shown_text(&detail),
                    ticked,
                    cx.listener(move |this, _, _, cx| {
                        if let Some(tick) = this
                            .play
                            .mods_offer
                            .as_mut()
                            .and_then(|offer| offer.ticked.get_mut(index))
                        {
                            *tick = !*tick;
                        }
                        cx.notify();
                    }),
                )
            },
        );
        let buttons = div()
            .flex()
            .gap_2()
            .child(
                Button::new("server-mods-take", "Take the ticked")
                    .small()
                    .tooltip("Runs these in the game for this session, and remembers your choice of each")
                    .on_click(cx.listener(|this, _, _, cx| this.answer_mods_offer(true, cx))),
            )
            .child(
                Button::new("server-mods-none", "Take none")
                    .small()
                    .tone(Tone::Secondary)
                    .tooltip("Joins with your own mods alone, and does not ask about these again")
                    .on_click(cx.listener(|this, _, _, cx| this.answer_mods_offer(false, cx))),
            );
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_size(scaled(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("The server offers mods"),
                )
                .child(hint(
                    theme,
                    "The game starts once you choose. Those taken run for this session alone, \
                     and can do what your own mods can.",
                ))
                .children(rows)
                .child(buttons)
                .into_any_element(),
        )
    }
}
