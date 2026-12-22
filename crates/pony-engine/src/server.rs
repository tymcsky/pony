//! The servers of the models. A session has a main one, and the user can give single models others,
//! for example a model in the cloud for some agents next to a local one.

use std::{collections::BTreeMap, sync::Arc};

use pony_providers::Provider;

use crate::Lane;

/// A server, and the way to it.
#[derive(Clone)]
pub struct Server {
    pub provider: Arc<dyn Provider>,
    /// Shared by everyone who uses the same server.
    pub lane: Arc<Lane>,
}

/// The servers of single models, by the name of the model's settings. The error says why one cannot
/// be used.
pub type OtherServers = BTreeMap<String, Result<Server, String>>;
