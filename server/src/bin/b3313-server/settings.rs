//! The settings a server runs with: its settings file, with the command line's address in place
//! of `listen`, and the ban list and key file they name. Starting, `--check` and `restart` all
//! read them so.

use b3313_server::Config;
use b3313_server::bans::{BanList, read_ban_file};
use b3313_server::config::Keeping;
use b3313_server::key_file::{self, beside, load_or_create};
use std::fmt::Write as _;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};

/// Where the settings come from.
pub struct Source {
    pub file: Option<PathBuf>,
    /// The command line's address, which takes the place of `listen`.
    pub address: Option<SocketAddr>,
}

/// Opens the ban list `config` names, joined by `unkept`, and puts its bans in `config`.
pub fn open_bans(config: &mut Config, unkept: &[IpAddr]) -> Result<BanList, String> {
    let bans = match &config.ban_file {
        Some(path) => BanList::open(path.clone(), unkept)?,
        None => BanList::new(None, unkept.to_vec()),
    };
    config.bans = bans.bans().to_vec();
    Ok(bans)
}

/// Where each game's shared progress is kept, if the settings say to keep it: beside the
/// server's key, which is where the server may write and what is copied to move it.
fn progress_folder(key_file: &Path) -> PathBuf {
    key_file
        .parent()
        .unwrap_or_else(|| Path::new(""))
        .to_owned()
}

/// What the server's owner is told of what becomes of the progress players get together,
/// kept in `folder` if it is kept: as the server starts, and by `--check`.
pub fn progress_said(keeping: Keeping, folder: &Path) -> String {
    match keeping {
        Keeping::Forget => "What each version's players get together is added to their own \
                            saves, and forgotten by the server when it stops (progress = forget)."
            .to_owned(),
        Keeping::Keep => format!(
            "What each version's players get together is added to their own saves, and kept in \
             {}, a file for each version, to give to whoever joins (progress = keep); `reset` \
             empties it.",
            folder.display()
        ),
        Keeping::Own => format!(
            "The saves played here are this server's own, kept in {}, a file for each version \
             (progress = own): players' games are started with them, their own saves are not \
             touched, and their programs must be newer than version 0.4.10. `reset` starts \
             everyone from nothing.",
            folder.display()
        ),
    }
}

/// The settings read, with what they name opened.
pub struct Loaded {
    /// With its bans and key filled in.
    pub config: Config,
    pub bans: BanList,
    pub key_file: PathBuf,
}

impl Source {
    /// Reads the settings, making nothing.
    pub fn read(&self) -> Result<Config, String> {
        let mut config = match &self.file {
            Some(path) => {
                let text = std::fs::read_to_string(path)
                    .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
                Config::parse(&text).map_err(|error| format!("{}: {error}", path.display()))?
            }
            None => Config::default(),
        };
        if let Some(address) = self.address {
            config.standalone.listen = address;
        }
        Ok(config)
    }

    /// Where the key is kept: where the settings say, or beside them, or, with no settings
    /// file, in the folder the server is run from. A server started again must be the same
    /// server, or its players' bridges, which join again only the server they were in, would
    /// refuse it.
    pub fn key_file(&self, config: &Config) -> PathBuf {
        config
            .key_file
            .clone()
            .unwrap_or_else(|| beside(self.file.as_deref().unwrap_or_else(|| Path::new(""))))
    }

    /// Reads the settings and opens what they name, making the key file if it is not there.
    /// `unkept` are bans made while no ban file kept them, which a ban file named now keeps
    /// from now on.
    pub fn load(&self, unkept: &[IpAddr]) -> Result<Loaded, String> {
        let mut config = self.read()?;
        let bans = open_bans(&mut config, unkept)?;
        let key_file = self.key_file(&config);
        config.key = Some(load_or_create(&key_file)?);
        config.progress_folder = Some(progress_folder(&key_file));
        Ok(Loaded {
            config,
            bans,
            key_file,
        })
    }

    /// Checks the settings and what they name, making nothing, and says what the server
    /// would run with.
    pub fn check(&self) -> Result<String, String> {
        let config = self.read()?;
        let bans = match &config.ban_file {
            Some(path) => {
                let count = read_ban_file(path)?.len();
                format!("kept in {} ({count} banned now)", path.display())
            }
            None => "kept until the server stops (no ban_file)".to_owned(),
        };
        let key_file = self.key_file(&config);
        let key = match key_file::read(&key_file)? {
            Some(_) => format!("kept in {}", key_file.display()),
            None => format!(
                "made in {} when the server first starts",
                key_file.display()
            ),
        };
        let mut text = match &self.file {
            Some(path) => format!("The settings in {} are valid.", path.display()),
            None => "With no settings file, every setting has its default.".to_owned(),
        };
        let password = if config.password.is_empty() {
            "no password: anyone with the address can join"
        } else {
            "a password to join"
        };
        let host = if config.host_password.is_empty() {
            "no host password: nobody is the host until you name one with `host`"
        } else {
            "a host password"
        };
        // Writing to a String cannot fail.
        let _ = write!(
            text,
            "\nThe server would listen on {}, for up to {} players, with {password}, and \
             {host}.\nBans are {bans}.\nIts key is {key}.",
            config.standalone.listen, config.max_players
        );
        let folder = progress_folder(&key_file);
        let folder = std::path::absolute(&folder).unwrap_or(folder);
        let _ = write!(text, "\n{}", progress_said(config.progress, &folder));
        if let Some(log) = &config.standalone.log_file {
            let _ = write!(text, "\nIts log is added to {}.", log.display());
        }
        Ok(text)
    }
}
