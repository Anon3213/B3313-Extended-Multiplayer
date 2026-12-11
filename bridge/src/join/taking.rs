//! The Lua mods a server offers, taken for a recompiled game before it starts
//! (`crate::server_mods`). No mod is needed to join: one that cannot be had is said, and the
//! session goes on without it.

use super::{Failure, Heard, Notice, Request, headline, left};
use crate::client::OfferLink;
use crate::server_mods::{self, Decision, OfferedMod, Taking};
use b3313_protocol::offers::Listing;
use b3313_protocol::secure::PublicKey;
use std::io;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::time::Duration;

/// How long a wait for the player's choice looks at a time for a stop.
const CHOICE_LOOK: Duration = Duration::from_millis(250);

/// The server asked, with its key if known, and the game it was asked for.
pub(super) type Asked = ((SocketAddr, Option<PublicKey>), u8);

impl Request {
    /// Takes the mods the server offers, `count` of them, over `offers`, the channel of the
    /// asking, as the player's settings say, asking them first if they say to; and says what
    /// the recompiled game is to be told of those it is to run. Nothing for a game other than
    /// the recompiled one started now, which alone runs these mods.
    ///
    /// # Errors
    /// Fails only if the player left meanwhile: a mod not taken is said, not a failure.
    pub(super) fn take_mods(
        &self,
        offers: Option<OfferLink>,
        (asked, count): (Asked, u8),
        stop: &AtomicBool,
        heard: &Heard,
    ) -> Result<Vec<(&'static str, String)>, Failure> {
        let (Some(recomp), Some(mut link)) = (self.chosen_recomp(), offers) else {
            return Ok(Vec::new());
        };
        if self.server_mods == Taking::Never {
            return Ok(Vec::new());
        }
        let notify = &heard.notify;
        let not_taken = |why: String| {
            let _ = notify.send(Notice::ModsNotTaken(why));
        };
        let Some(cache) = crate::files::folder().map(|folder| folder.join(server_mods::CACHE))
        else {
            not_taken(
                "The server's mods were not taken: this PC has no folder to keep them in."
                    .to_owned(),
            );
            return Ok(Vec::new());
        };
        let mut go_on = || !stop.load(Ordering::Relaxed);
        let listings = match server_mods::list(&mut link, count, &mut go_on) {
            Ok(listings) => listings,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => return Err(left()),
            Err(error) => {
                not_taken(format!("The server's mods were not taken: {error}."));
                return Ok(Vec::new());
            }
        };
        let offered = server_mods::compare(listings, &recomp.mods_folder());
        let taken = match server_mods::decide(offered, self.server_mods, &self.mod_choices) {
            Decision::Taken(taken) => taken,
            Decision::Asking(asking) => choose(asking, stop, heard)?,
        };
        let kept = self.fetch_missing(link, &taken, (&cache, asked), stop, heard)?;
        if !kept.is_empty() {
            let _ = notify.send(Notice::ModsTaken(kept.clone()));
        }
        Ok(server_mods::environment(&cache, &kept))
    }

    /// Fetches into the cache in `cache` those of `taken` it lacks, over `link`, and says
    /// which of `taken` it then has.
    fn fetch_missing(
        &self,
        mut link: OfferLink,
        taken: &[Listing],
        (cache, asked): (&Path, Asked),
        stop: &AtomicBool,
        heard: &Heard,
    ) -> Result<Vec<Listing>, Failure> {
        let notify = &heard.notify;
        let missing: Vec<&Listing> = taken
            .iter()
            .filter(|listing| !server_mods::is_cached(cache, &listing.hash))
            .collect();
        let of = missing
            .iter()
            .map(|listing| usize::try_from(listing.size).unwrap_or(usize::MAX))
            .fold(0, usize::saturating_add);
        let mut done = 0;
        let mut asked_again = false;
        let mut go_on = || !stop.load(Ordering::Relaxed);
        let mut kept = Vec::new();
        for listing in taken {
            if !missing.contains(&listing) {
                kept.push(listing.clone());
                continue;
            }
            let done_before = done;
            loop {
                let mut progress = |bytes: usize| {
                    done += bytes;
                    let _ = notify.send(Notice::ModsFetching { done, of });
                };
                let fetched =
                    server_mods::fetch(&mut link, listing, cache, &mut go_on, &mut progress);
                match fetched {
                    Ok(()) => kept.push(listing.clone()),
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => return Err(left()),
                    // The server lets go of an asking unheard for a minute, as one is while the
                    // player chooses: it is asked anew, once.
                    Err(error) if error.kind() == io::ErrorKind::TimedOut && !asked_again => {
                        asked_again = true;
                        // Fetched again from its start, as a new asking holds nothing of it.
                        done = done_before;
                        match self.ask(asked.0, asked.1, stop) {
                            Ok((_, Some(again))) => {
                                link = again;
                                continue;
                            }
                            Ok((_, None)) => {
                                let why =
                                    "The server's mods were not taken: it no longer offers any.";
                                let _ = notify.send(Notice::ModsNotTaken(why.to_owned()));
                                return Ok(kept);
                            }
                            Err(failure) if failure.0 == headline::LEFT => return Err(failure),
                            Err((_, why, _)) => {
                                let why = format!("The server's mods were not taken: {why}");
                                let _ = notify.send(Notice::ModsNotTaken(why));
                                return Ok(kept);
                            }
                        }
                    }
                    Err(error) => {
                        let why = format!("{} was not taken: {error}.", listing.id);
                        let _ = notify.send(Notice::ModsNotTaken(why));
                    }
                }
                break;
            }
        }
        Ok(kept)
    }
}

/// Of `asking`, the mods the player chooses to take, by their answer to `Notice::ModsOffered`.
///
/// # Errors
/// Fails if the player left before they chose.
fn choose(
    asking: Vec<OfferedMod>,
    stop: &AtomicBool,
    heard: &Heard,
) -> Result<Vec<Listing>, Failure> {
    let _ = heard.notify.send(Notice::ModsOffered(asking.clone()));
    loop {
        if stop.load(Ordering::Relaxed) {
            return Err(left());
        }
        match heard.choices.recv_timeout(CHOICE_LOOK) {
            Ok(chosen) => {
                let taken = asking
                    .into_iter()
                    .filter(|offer| chosen.contains(&offer.listing.hash))
                    .map(|offer| offer.listing);
                return Ok(taken.collect());
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Err(left()),
        }
    }
}
