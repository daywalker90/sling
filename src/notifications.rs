use anyhow::Error;
use cln_plugin::Plugin;
use cln_rpc::Notification;

use crate::{model::PluginState, util::write_liquidity};

pub async fn shutdown_handler(
    plugin: Plugin<PluginState>,
    v: serde_json::Value,
) -> Result<(), Error> {
    match serde_json::from_value::<Notification>(v) {
        Ok(Notification::Shutdown(_)) => log::debug!("Got shutdown notification"),
        Ok(other) => log::warn!("Unexpected notification in shutdown handler: {other:?}"),
        Err(e) => log::warn!("Could not deserialize shutdown notification: {e}"),
    }
    write_liquidity(plugin.clone()).await?;
    plugin.shutdown()
}
