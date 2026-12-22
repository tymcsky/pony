//! Where the API key comes from.
//!
//! A key in the environment wins, then the one in the system's credential store, then whatever else
//! the Anthropic SDK finds, such as a sign-in made with `ant auth login`.

use std::{
    env,
    io::{self, IsTerminal, Read},
};

use anthropic::{Client, ClientBuilder, credentials::profiles::ConfigDir};
use anyhow::{Context, bail};
use clap::Subcommand;
use keyring::{Entry, Error};

/// Variables with credentials. Commands that the agent runs do not see them.
pub const SECRET_VARIABLES: [&str; 2] = ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"];

const HELP: &str = "No API key was found. Create one at https://platform.claude.com/settings/keys \
                    and save it with `poney auth login`, or set ANTHROPIC_API_KEY.";

#[derive(Subcommand)]
pub enum Action {
    /// Save an API key in the system's credential store
    Login,
    /// Show which credentials would be used
    Status,
    /// Delete the saved API key
    Logout,
}

fn entry() -> keyring::Result<Entry> {
    Entry::new("poney", "anthropic")
}

fn saved_key() -> keyring::Result<Option<String>> {
    match entry().and_then(|entry| entry.get_password()) {
        Ok(key) => Ok(Some(key)),
        Err(Error::NoEntry) => Ok(None),
        Err(error) => Err(error),
    }
}

fn variable() -> Option<&'static str> {
    let is_set = |name: &&str| env::var_os(name).is_some_and(|value| !value.is_empty());
    SECRET_VARIABLES.into_iter().find(is_set)
}

/// Whether the SDK has a place to look in. Without this check a missing key would only be noticed
/// after the first message.
fn sdk_has_credentials() -> bool {
    let federation = env::var_os("ANTHROPIC_FEDERATION_RULE_ID").is_some();
    federation || ConfigDir::from_env().is_ok_and(|folder| folder.path().is_dir())
}

/// A server from the settings gets no key. A gateway that needs one is set up with
/// ANTHROPIC_BASE_URL and ANTHROPIC_API_KEY.
pub fn client(base_url: Option<&str>) -> anyhow::Result<Client> {
    let mut builder = ClientBuilder::from_env();
    if let Some(url) = base_url {
        return Ok(builder.base_url(url).without_auth().build()?);
    }
    if variable().is_none() {
        // Systems without a credential store are common, for example containers.
        match saved_key() {
            Ok(Some(key)) => builder = builder.api_key(key),
            Ok(None) | Err(_) if sdk_has_credentials() => {}
            Ok(None) | Err(_) => bail!(HELP),
        }
    }
    Ok(builder.build()?)
}

pub fn run(action: &Action) -> anyhow::Result<()> {
    match action {
        Action::Login => login(),
        Action::Status => status(),
        Action::Logout => {
            match entry().and_then(|entry| entry.delete_credential()) {
                Ok(()) => println!("Deleted the saved API key."),
                Err(Error::NoEntry) => println!("No API key was saved."),
                Err(error) => return Err(error).context("cannot reach the credential store"),
            }
            Ok(())
        }
    }
}

fn login() -> anyhow::Result<()> {
    let key = if io::stdin().is_terminal() {
        rpassword::prompt_password("Anthropic API key (hidden): ")?
    } else {
        let mut key = String::new();
        io::stdin().read_to_string(&mut key)?;
        key
    };
    let key = key.trim();
    if key.is_empty() || key.contains(char::is_whitespace) {
        bail!("that is not an API key");
    }
    entry()
        .and_then(|entry| entry.set_password(key))
        .context("cannot save the key in the credential store. Set ANTHROPIC_API_KEY instead")?;
    println!("Saved the API key in the system's credential store.");
    if let Some(name) = variable() {
        println!("Note: {name} is set, and it is used instead of the saved key.");
    }
    Ok(())
}

fn status() -> anyhow::Result<()> {
    if let Some(name) = variable() {
        println!("Using {name} from the environment.");
        return Ok(());
    }
    match saved_key() {
        Ok(Some(_)) => {
            println!("Using the API key in the system's credential store.");
            return Ok(());
        }
        Ok(None) => {}
        Err(error) => println!("The system's credential store cannot be used: {error}"),
    }
    client(None)?;
    println!("Using the credentials that the Anthropic SDK found.");
    Ok(())
}
