//! Which of the messages the server sends whole is its last word. Each stands in place of the
//! one before, and carries no number of its own, so one the network held up until after a
//! later one would take that back until the server next sends it: the nonces of the datagrams
//! they came in, which only rise as the server sends them, tell which is the later.
//!
//! The session's world and progress need none of this: the first never changes once set, and
//! the second only grows, and is only ever added to the game's.

use crate::mailbox::Place;
use crate::objects::ObjectNews;
use b3313_protocol::ObjectSet;

/// The nonce of the latest datagram a message of one kind was taken from.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Newest(Option<u64>);

impl Newest {
    /// Whether a message that came under `nonce` is the latest yet; if so, it is taken. One
    /// under the same nonce is: a bundle's messages are in the order they were sent.
    pub(super) fn take(&mut self, nonce: u64) -> bool {
        let is_newest = self.0.is_none_or(|last| nonce >= last);
        if is_newest {
            self.0 = Some(nonce);
        }
        is_newest
    }
}

/// The latest of each kind of message that is sent whole.
#[derive(Debug, Default)]
pub(super) struct LastWords {
    pub(super) rules: Newest,
    pub(super) settings: Newest,
    pub(super) mode: Newest,
    pub(super) timer: Newest,
    pub(super) roster: Newest,
    pub(super) objects: LastObjects,
}

/// The server's last word on who runs which object, and where.
#[derive(Debug, Default)]
pub(super) struct LastObjects {
    newest: Newest,
    told: Option<Told>,
}

#[derive(Debug)]
struct Told {
    place: Place,
    owned: ObjectSet,
    gone: ObjectSet,
    children: Option<Vec<u16>>,
}

impl LastObjects {
    /// What to take of `news`, which came under `nonce`. Of news come late, its states, as the
    /// server sends each only once and the later news may have none of the same objects; who
    /// runs what, what is gone and what is alive stay as last told. Nothing of news come late
    /// about a place the player has left.
    pub(super) fn take(&mut self, news: ObjectNews, nonce: u64) -> Option<ObjectNews> {
        if self.newest.take(nonce) {
            self.told = Some(Told {
                place: news.place,
                owned: news.owned,
                gone: news.gone,
                children: news.children.clone(),
            });
            return Some(news);
        }
        let told = self.told.as_ref().filter(|told| told.place == news.place)?;
        Some(ObjectNews {
            place: told.place,
            owned: told.owned,
            gone: told.gone,
            children: told.children.clone(),
            states: news.states,
        })
    }
}
