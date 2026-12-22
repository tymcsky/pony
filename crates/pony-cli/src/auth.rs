//! Where the API key comes from.
//!
//! A key in the environment wins, then the one in the system's credential store, then whatever else
//! the Anthropic SDK finds, such as a sign-in made with `ant auth login`.

use std::{
    env,
    io::{self, IsTerminal, Read},
    sync::Arc,
};

use anthropic::{Client, ClientBuilder, credentials::profiles::ConfigDir};
use anyhow::{Context, bail};
use clap::Subcommand;
use keyring::{Entry, Error};
use pony_engine::{
    Settings,
    settings::{Api, ModelSettings},
};
use pony_providers::{
    Provider,
    anthropic::Anthropic,
    openai::{self, OpenAi},
};

/// Variables with credentials. Commands that the agent runs do not see them.
pub const SECRET_VARIABLES: [&str; 3] = ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", OPENAI_KEY];
const OPENAI_KEY: &str = "OPENAI_API_KEY";

const HELP: &str = "No API key was found. Create one at https://platform.claude.com/settings/keys \
                    and save it with `pony auth login`, or set ANTHROPIC_API_KEY.";

#[derive(Subcommand)]
pub enum Action {
    /// Save an API key in the system's credential store
    Login {
        /// Save a key for OpenAI instead of Anthropic
        #[arg(long)]
        openai: bool,
    },
    /// Show which credentials would be used
    Status,
    /// Delete the saved API key
    Logout {
        /// Delete the key for OpenAI instead of Anthropic
        #[arg(long)]
        openai: bool,
    },
}

const ANTHROPIC: &str = "anthropic";
const OPENAI: &str = "openai";

pub fn entry(service: &str) -> keyring::Result<Entry> {
    Entry::new("pony", service)
}

/// Where a key is that was saved when Pony was still called Poney.
fn old_entry(service: &str) -> keyring::Result<Entry> {
    Entry::new("poney", service)
}

pub fn saved_key(service: &str) -> keyring::Result<Option<String>> {
    for entry in [entry(service)?, old_entry(service)?] {
        match entry.get_password() {
            Ok(key) => return Ok(Some(key)),
            Err(Error::NoEntry) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(None)
}

/// Returns whether there was a key.
pub fn delete_key(service: &str) -> keyring::Result<bool> {
    let mut found = false;
    // Both have to go, or the old one would be used again.
    for entry in [entry(service)?, old_entry(service)?] {
        match entry.delete_credential() {
            Ok(()) => found = true,
            Err(Error::NoEntry) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(found)
}

fn variable() -> Option<&'static str> {
    let is_set = |name: &&str| env::var_os(name).is_some_and(|value| !value.is_empty());
    SECRET_VARIABLES[..2].iter().copied().find(is_set)
}

/// Whether the SDK has a place to look in. Without this check a missing key would only be noticed
/// after the first message.
fn sdk_has_credentials() -> bool {
    let federation = env::var_os("ANTHROPIC_FEDERATION_RULE_ID").is_some();
    federation || ConfigDir::from_env().is_ok_and(|folder| folder.path().is_dir())
}

/// The provider that the settings ask for.
pub fn provider(settings: &Settings) -> anyhow::Result<Arc<dyn Provider>> {
    let url = settings.base_url.as_deref();
    let key = key(url, settings.api_key_env.as_deref())?;
    Ok(match settings.provider {
        Api::Anthropic => Arc::new(Anthropic::new(client(url, key)?)),
        Api::OpenAi => Arc::new(open_ai(url, key)?),
    })
}

/// The provider of a model that has a server of its own, by the name of the model's settings.
pub fn provider_of(name: &str, own: &ModelSettings) -> anyhow::Result<Arc<dyn Provider>> {
    let url = own.base_url.as_deref();
    let key = key(url, own.api_key_env.as_deref())?;
    Ok(match own.provider.unwrap_or_default() {
        Api::Anthropic => Arc::new(Anthropic::new(client(url, key)?).named(name)),
        Api::OpenAi => Arc::new(open_ai(url, key)?.named(name)),
    })
}

/// A server from the settings only gets the key that they name for it.
fn key(url: Option<&str>, variable: Option<&str>) -> anyhow::Result<Option<String>> {
    Ok(match variable {
        None => None,
        Some(_) if url.is_none() => bail!("api_key_env in the settings only works with base_url"),
        Some(name) => {
            let key = env::var(name).ok().filter(|key| !key.is_empty());
            Some(key.with_context(|| {
                format!("the variable {name}, which api_key_env in the settings names, is not set")
            })?)
        }
    })
}

fn open_ai(url: Option<&str>, key: Option<String>) -> anyhow::Result<OpenAi> {
    Ok(match url {
        Some(url) => OpenAi::new(url, key)?,
        None => OpenAi::new(openai::BASE_URL, Some(openai_key()?))?,
    })
}

fn openai_key() -> anyhow::Result<String> {
    if let Some(key) = env::var(OPENAI_KEY).ok().filter(|key| !key.is_empty()) {
        return Ok(key);
    }
    let saved = saved_key(OPENAI).ok().flatten();
    saved.context(
        "No OpenAI key was found. Save one with `pony auth login --openai`, or set \
         OPENAI_API_KEY",
    )
}

fn client(base_url: Option<&str>, key: Option<String>) -> anyhow::Result<Client> {
    let mut builder = ClientBuilder::from_env();
    if let Some(url) = base_url {
        let builder = builder.base_url(url);
        return Ok(match key {
            Some(key) => builder.api_key(key).build()?,
            None => builder.without_auth().build()?,
        });
    }
    if variable().is_none() {
        // Systems without a credential store are common, for example containers.
        match saved_key(ANTHROPIC) {
            Ok(Some(key)) => builder = builder.api_key(key),
            Ok(None) | Err(_) if sdk_has_credentials() => {}
            Ok(None) | Err(_) => bail!(HELP),
        }
    }
    Ok(builder.build()?)
}

pub fn run(action: &Action) -> anyhow::Result<()> {
    match action {
        Action::Login { openai } => login(*openai),
        Action::Status => status(),
        Action::Logout { openai } => {
            let service = if *openai { OPENAI } else { ANTHROPIC };
            match delete_key(service).context("cannot reach the credential store")? {
                true => println!("Deleted the saved API key."),
                false => println!("No API key was saved."),
            }
            Ok(())
        }
    }
}

fn login(openai: bool) -> anyhow::Result<()> {
    let (service, name) = match openai {
        true => (OPENAI, "OpenAI"),
        false => (ANTHROPIC, "Anthropic"),
    };
    let key = if io::stdin().is_terminal() {
        rpassword::prompt_password(format!("{name} API key (hidden): "))?
    } else {
        let mut key = String::new();
        io::stdin().read_to_string(&mut key)?;
        key
    };
    let key = key.trim();
    if key.is_empty() || key.contains(char::is_whitespace) {
        bail!("that is not an API key");
    }
    let variable_name = if openai {
        OPENAI_KEY
    } else {
        SECRET_VARIABLES[0]
    };
    let saved = entry(service).and_then(|entry| entry.set_password(key));
    saved.with_context(|| {
        format!("cannot save the key in the credential store. Set {variable_name} instead")
    })?;
    println!("Saved the API key in the system's credential store.");
    if let Some(name) = variable().filter(|_| !openai) {
        println!("Note: {name} is set, and it is used instead of the saved key.");
    }
    Ok(())
}

fn status() -> anyhow::Result<()> {
    if openai_key().is_ok() {
        println!(
            "There is a key for OpenAI. It is used if the settings say provider = \"openai\"."
        );
    }
    if let Some(name) = variable() {
        println!("Using {name} from the environment.");
        return Ok(());
    }
    match saved_key(ANTHROPIC) {
        Ok(Some(_)) => {
            println!("Using the API key in the system's credential store.");
            return Ok(());
        }
        Ok(None) => {}
        Err(error) => println!("The system's credential store cannot be used: {error}"),
    }
    client(None, None)?;
    println!("Using the credentials that the Anthropic SDK found.");
    Ok(())
}
