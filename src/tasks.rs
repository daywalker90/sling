use std::{
    collections::hash_map,
    fs::File,
    io::BufReader,
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::Error;
use cln_plugin::Plugin;
use cln_rpc::{
    ClnRpc,
    model::{
        requests::{AskrenelistlayersRequest, ListnodesRequest, ListpeerchannelsRequest},
        responses::AskrenelistlayersLayersObservationsResult,
    },
    primitives::{Amount, ChannelState, ShortChannelIdDir},
};
use tokio::{
    fs,
    time::{self, Instant},
};

use crate::{
    gossip::read_gossip_store,
    model::{
        FAILURES_SUFFIX,
        FailureReb,
        Liquidity,
        PLUGIN_NAME,
        PluginState,
        PubKeyBytes,
        SUCCESSES_SUFFIX,
        ShortChannelIdDirState,
        SuccessReb,
    },
};

pub async fn refresh_aliasmap(plugin: Plugin<PluginState>) -> Result<(), Error> {
    loop {
        let now = Instant::now();
        let rpc_path;
        let interval;
        {
            let config = plugin.state().config.lock();
            rpc_path = config.rpc_path.clone();
            interval = config.refresh_aliasmap_interval;
        }
        let mut rpc = ClnRpc::new(&rpc_path).await?;
        {
            let nodes = rpc.call_typed(&ListnodesRequest { id: None }).await?.nodes;
            *plugin.state().alias_peer_map.lock() = nodes
                .into_iter()
                .filter_map(|node| node.alias.map(|alias| (node.nodeid, alias)))
                .collect();
        }
        log::info!(
            "Refreshing alias map done in {}ms!",
            now.elapsed().as_millis()
        );
        time::sleep(Duration::from_secs(interval)).await;
    }
}

pub async fn refresh_listpeerchannels_loop(plugin: Plugin<PluginState>) -> Result<(), Error> {
    loop {
        {
            refresh_listpeerchannels(plugin.clone()).await?;
        }
        time::sleep(Duration::from_secs(1)).await;
    }
}

pub async fn refresh_listpeerchannels(plugin: Plugin<PluginState>) -> Result<(), Error> {
    let rpc_path;
    {
        let config = plugin.state().config.lock();
        rpc_path = config.rpc_path.clone();
    }
    let mut rpc = ClnRpc::new(&rpc_path).await?;

    let now = Instant::now();
    *plugin.state().peer_channels.lock() = rpc
        .call_typed(&ListpeerchannelsRequest {
            id: None,
            short_channel_id: None,
            channel_id: None,
        })
        .await?
        .channels
        .into_iter()
        .filter_map(|channel| channel.short_channel_id.map(|id| (id, channel)))
        .collect();
    log::trace!("Peerchannels refreshed in {}ms", now.elapsed().as_millis());
    Ok(())
}

#[allow(clippy::too_many_lines)]
pub async fn refresh_graph(plugin: Plugin<PluginState>) -> Result<(), Error> {
    let my_pubkey = plugin.state().config.lock().pubkey_bytes;
    let mut is_startup = true;

    let gossip_path = Path::new(&plugin.configuration().lightning_dir).join("gossip_store");

    let gossip_file = File::open(&gossip_path)?;

    let mut reader = BufReader::new(gossip_file);

    let mut store_hint = None;
    let mut reset_graph = true;

    let interval;
    {
        let config = plugin.state().config.lock();
        if config.network == "bitcoin" {
            interval = 10;
        } else {
            interval = 1;
        }
    }

    loop {
        {
            let now = Instant::now();
            {
                log::debug!("Getting all channels in gossip_store...");
                loop {
                    let do_reset = reset_graph;
                    reset_graph = false;
                    match read_gossip_store(
                        plugin.clone(),
                        &mut reader,
                        &mut is_startup,
                        store_hint,
                        do_reset,
                    )
                    .await
                    {
                        Ok(Some(ns)) => {
                            if ns.missed_compaction {
                                store_hint = None;
                                reset_graph = true;
                            } else if ns.equivalent_offset != 0 {
                                store_hint = Some(ns);
                            } else {
                                store_hint = None;
                                reset_graph = true;
                            }
                            log::info!("Gossip store ended, reopening file...");

                            let gossip_file = File::open(&gossip_path)?;
                            reader = BufReader::new(gossip_file);

                            is_startup = true;
                        }
                        Ok(None) => {
                            store_hint = None;
                            break;
                        }
                        Err(e) => {
                            return Err(e);
                        }
                    }
                }
                log::debug!(
                    "Reading gossip store done after {}ms!",
                    now.elapsed().as_millis()
                );

                let mut lngraph = plugin.state().graph.lock();
                log::debug!(
                    "{} public channels in sling graph after {}ms!",
                    lngraph.public_channel_count(),
                    now.elapsed().as_millis()
                );

                let local_channels = plugin.state().peer_channels.lock().clone();
                let timestamp = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_secs();
                log::debug!(
                    "Got {} local channels after {}ms!",
                    local_channels.len(),
                    now.elapsed().as_millis()
                );
                for chan in local_channels.values() {
                    let Some(private) = chan.private else {
                        log::debug!("{:?} is missing private field", chan.short_channel_id);
                        continue;
                    };
                    if !private {
                        continue;
                    }
                    if !(chan.state == ChannelState::CHANNELD_NORMAL
                        || chan.state == ChannelState::CHANNELD_AWAITING_SPLICE)
                    {
                        continue;
                    }
                    let Some(scid) = chan.short_channel_id else {
                        continue;
                    };
                    let Some(direction) = chan.direction else {
                        log::debug!("{scid} is missing direction field");
                        continue;
                    };
                    let local_alias = chan.alias.as_ref().and_then(|l| l.local);
                    let remote_alias = chan.alias.as_ref().and_then(|l| l.remote);
                    let Some(updates) = &chan.updates else {
                        log::debug!("{scid} is missing updates field");
                        continue;
                    };
                    let Ok(local_base_fee) =
                        u32::try_from(Amount::msat(&updates.local.fee_base_msat))
                    else {
                        log::debug!("{scid} local fee_base_msat exceeds u32::MAX");
                        continue;
                    };

                    lngraph.insert(
                        ShortChannelIdDir {
                            short_channel_id: scid,
                            direction,
                        },
                        ShortChannelIdDirState {
                            source: my_pubkey,
                            destination: PubKeyBytes::from_pubkey(&chan.peer_id),
                            scid_alias: local_alias,
                            fee_per_millionth: updates.local.fee_proportional_millionths,
                            base_fee_millisatoshi: local_base_fee,
                            htlc_maximum_msat: updates.local.htlc_maximum_msat,
                            htlc_minimum_msat: updates.local.htlc_minimum_msat,
                            delay: updates.local.cltv_expiry_delta,
                            active: chan.peer_connected,
                            last_update: u32::try_from(timestamp)?,
                            private: true,
                            inbound_fee: None,
                        },
                    );

                    if let Some(remote_updates) = &updates.remote {
                        let Ok(remote_base_fee) =
                            u32::try_from(Amount::msat(&remote_updates.fee_base_msat))
                        else {
                            log::debug!("{scid} remote fee_base_msat exceeds u32::MAX");
                            continue;
                        };
                        lngraph.insert(
                            ShortChannelIdDir {
                                short_channel_id: scid,
                                direction: direction ^ 1,
                            },
                            ShortChannelIdDirState {
                                source: PubKeyBytes::from_pubkey(&chan.peer_id),
                                destination: my_pubkey,
                                scid_alias: remote_alias,
                                fee_per_millionth: remote_updates.fee_proportional_millionths,
                                base_fee_millisatoshi: remote_base_fee,
                                htlc_maximum_msat: remote_updates.htlc_maximum_msat,
                                htlc_minimum_msat: remote_updates.htlc_minimum_msat,
                                delay: remote_updates.cltv_expiry_delta,
                                active: chan.peer_connected,
                                last_update: u32::try_from(timestamp)?,
                                private: true,
                                inbound_fee: None,
                            },
                        );
                    } else {
                        log::debug!(
                            "No remote gossip found for private channel {scid}, \
                            not adding that direction to graph"
                        );
                    }
                }

                lngraph.retain(|k, v| {
                    !v.private
                        || if let Some(c) = local_channels.get(&k.short_channel_id) {
                            c.state == ChannelState::CHANNELD_NORMAL
                                || c.state == ChannelState::CHANNELD_AWAITING_SPLICE
                        } else {
                            false
                        }
                });

                log::debug!(
                    "{} private channels in sling graph after {}ms!",
                    lngraph.private_channel_count(),
                    now.elapsed().as_millis()
                );
                log::debug!(
                    "channels with inbound fees: {}",
                    lngraph.inbound_fee_channel_count()
                );
            }
            log::debug!("Refreshed graph in {}ms!", now.elapsed().as_millis());
        }
        time::sleep(Duration::from_secs(interval)).await;
    }
}

pub async fn refresh_liquidity(plugin: Plugin<PluginState>) -> Result<(), Error> {
    loop {
        let interval = plugin.state().config.lock().reset_liquidity_interval;
        {
            let now = Instant::now();
            let timestamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs();
            let mut liquidity = plugin.state().liquidity.lock();
            let cutoff = timestamp.saturating_sub(interval.saturating_mul(60));
            liquidity.retain(|_, v| v.liquidity_age > cutoff);
            log::info!(
                "Refreshed {} liquidity beliefs in {}ms!",
                liquidity.len(),
                now.elapsed().as_millis()
            );
        }
        time::sleep(Duration::from_secs(interval.saturating_mul(60).min(120))).await;
    }
}

pub async fn clear_tempbans(plugin: Plugin<PluginState>) -> Result<(), Error> {
    loop {
        {
            let now_secs = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs();
            plugin
                .state()
                .temp_chan_bans
                .lock()
                .retain(|_c, t| *t > now_secs.saturating_sub(600));
            plugin
                .state()
                .bad_fwd_nodes
                .lock()
                .retain(|_c, t| *t > now_secs.saturating_sub(3_600));
        }
        time::sleep(Duration::from_secs(100)).await;
    }
}

#[allow(clippy::too_many_lines)]
pub async fn clear_stats(plugin: Plugin<PluginState>) -> Result<(), Error> {
    let sling_dir = Path::new(&plugin.configuration().lightning_dir).join(PLUGIN_NAME);
    loop {
        {
            let now = Instant::now();
            let successes = SuccessReb::read_from_files(&sling_dir, None).await?;
            let failures = FailureReb::read_from_files(&sling_dir, None).await?;

            let stats_delete_successes_age =
                plugin.state().config.lock().stats_delete_successes_age;
            let stats_delete_failures_age = plugin.state().config.lock().stats_delete_failures_age;
            let stats_delete_successes_size =
                plugin.state().config.lock().stats_delete_successes_size;
            let stats_delete_failures_size =
                plugin.state().config.lock().stats_delete_failures_size;
            let sys_time_now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs();
            let succ_age = sys_time_now
                .saturating_sub(stats_delete_successes_age.saturating_mul(24 * 60 * 60));
            let fail_age =
                sys_time_now.saturating_sub(stats_delete_failures_age.saturating_mul(24 * 60 * 60));
            for (chan_id, rebs) in successes {
                let rebs_len = rebs.len();
                let filtered_rebs = if stats_delete_successes_age > 0 {
                    rebs.into_iter()
                        .filter(|c| c.completed_at >= succ_age)
                        .collect::<Vec<SuccessReb>>()
                } else {
                    rebs
                };
                let filtered_rebs_len = filtered_rebs.len();
                log::debug!(
                    "{}: filtered {} success entries because of age",
                    chan_id,
                    rebs_len - filtered_rebs_len
                );
                let pruned_rebs = if stats_delete_successes_size > 0
                    && filtered_rebs_len as u64 > stats_delete_successes_size
                {
                    filtered_rebs
                        .into_iter()
                        .skip(filtered_rebs_len - usize::try_from(stats_delete_successes_size)?)
                        .collect::<Vec<SuccessReb>>()
                } else {
                    filtered_rebs
                };
                log::debug!(
                    "{}: filtered {} success entries because of size",
                    chan_id,
                    filtered_rebs_len - pruned_rebs.len()
                );
                if pruned_rebs.len() == rebs_len {
                    continue;
                }
                let file_path = sling_dir.join(chan_id.to_string() + "_" + SUCCESSES_SUFFIX);
                if pruned_rebs.is_empty() {
                    let _ = fs::remove_file(&file_path).await;
                    continue;
                }
                let mut content: Vec<u8> = vec![];
                for reb in &pruned_rebs {
                    let serialized = serde_json::to_string(&reb)?;
                    content.extend(format!("{serialized}\n").as_bytes());
                }

                let tmp_path = sling_dir.join(format!("{chan_id}_{SUCCESSES_SUFFIX}.tmp"));
                fs::write(&tmp_path, &content).await?;
                fs::rename(&tmp_path, &file_path).await?;
            }
            for (chan_id, rebs) in failures {
                let rebs_len = rebs.len();
                let filtered_rebs = if stats_delete_failures_age > 0 {
                    rebs.into_iter()
                        .filter(|c| c.created_at >= fail_age)
                        .collect::<Vec<FailureReb>>()
                } else {
                    rebs
                };
                let filtered_rebs_len = filtered_rebs.len();
                log::debug!(
                    "{}: filtered {} failure entries because of age",
                    chan_id,
                    rebs_len - filtered_rebs_len
                );
                let pruned_rebs = if stats_delete_failures_size > 0
                    && filtered_rebs_len as u64 > stats_delete_failures_size
                {
                    filtered_rebs
                        .into_iter()
                        .skip(filtered_rebs_len - usize::try_from(stats_delete_failures_size)?)
                        .collect::<Vec<FailureReb>>()
                } else {
                    filtered_rebs
                };
                log::debug!(
                    "{}: filtered {} failure entries because of size",
                    chan_id,
                    filtered_rebs_len - pruned_rebs.len()
                );
                if pruned_rebs.len() == rebs_len {
                    continue;
                }
                let file_path = sling_dir.join(chan_id.to_string() + "_" + FAILURES_SUFFIX);
                if pruned_rebs.is_empty() {
                    let _ = fs::remove_file(&file_path).await;
                    continue;
                }
                let mut content: Vec<u8> = vec![];
                for reb in &pruned_rebs {
                    let serialized = serde_json::to_string(&reb)?;
                    content.extend(format!("{serialized}\n").as_bytes());
                }

                let tmp_path = sling_dir.join(format!("{chan_id}_{FAILURES_SUFFIX}.tmp"));
                fs::write(&tmp_path, &content).await?;
                fs::rename(&tmp_path, &file_path).await?;
            }
            log::debug!("Pruned stats successfully in {}s!", now.elapsed().as_secs());
        }
        time::sleep(Duration::from_secs(21_600)).await;
    }
}

pub async fn read_askrene_liquidity(plugin: Plugin<PluginState>) -> Result<(), Error> {
    let rpc_path = plugin.state().config.lock().rpc_path.clone();
    let mut rpc = ClnRpc::new(&rpc_path).await?;
    loop {
        {
            let interval = plugin
                .state()
                .config
                .lock()
                .reset_liquidity_interval
                .saturating_mul(60);
            let now = Instant::now();
            let timestamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs();
            let cutoff = timestamp.saturating_sub(interval);
            let Ok(xpay_layer_resp) = rpc
                .call_typed(&AskrenelistlayersRequest {
                    layer: Some("xpay".to_owned()),
                })
                .await
            else {
                log::debug!("askrene did not create xpay layer yet");
                time::sleep(Duration::from_secs(1)).await;
                continue;
            };

            let Some(xpay_layer) = xpay_layer_resp.layers.first() else {
                log::debug!("askrene did not create xpay layer yet");
                time::sleep(Duration::from_secs(1)).await;
                continue;
            };
            let mut liquidity = plugin.state().liquidity.lock();
            let mut counter = 0;
            for belief in &xpay_layer.constraints {
                let Some(belief_timestamp) = belief.timestamp else {
                    continue;
                };
                let belief_maximum_msat = if let Some(mm) = belief.maximum_msat {
                    mm.msat()
                } else {
                    continue;
                };
                if belief_timestamp < cutoff {
                    continue;
                }
                counter += 1;
                match liquidity.entry(belief.short_channel_id_dir) {
                    hash_map::Entry::Occupied(mut occupied_entry) => {
                        if occupied_entry.get().liquidity_age < belief_timestamp {
                            *occupied_entry.get_mut() = Liquidity {
                                liquidity_msat: belief_maximum_msat,
                                liquidity_age: belief_timestamp,
                            };
                        }
                    }
                    hash_map::Entry::Vacant(vacant_entry) => {
                        vacant_entry.insert(Liquidity {
                            liquidity_msat: belief_maximum_msat,
                            liquidity_age: belief_timestamp,
                        });
                    }
                }
            }
            if let Some(observations) = &xpay_layer.observations {
                for obs in observations {
                    if obs.result != AskrenelistlayersLayersObservationsResult::FAILED
                        || obs.timestamp < cutoff
                    {
                        continue;
                    }
                    let Some(belief_maximum_msat) = obs.amount_msat.msat().checked_sub(1) else {
                        log::warn!(
                            "Skipping failed askrene observation with 0 msat for {}",
                            obs.short_channel_id_dir
                        );
                        continue;
                    };
                    counter += 1;
                    match liquidity.entry(obs.short_channel_id_dir) {
                        hash_map::Entry::Occupied(mut occupied_entry) => {
                            if occupied_entry.get().liquidity_age < obs.timestamp {
                                *occupied_entry.get_mut() = Liquidity {
                                    liquidity_msat: belief_maximum_msat,
                                    liquidity_age: obs.timestamp,
                                };
                            }
                        }
                        hash_map::Entry::Vacant(vacant_entry) => {
                            vacant_entry.insert(Liquidity {
                                liquidity_msat: belief_maximum_msat,
                                liquidity_age: obs.timestamp,
                            });
                        }
                    }
                }
            }
            log::info!(
                "Read {} askrene liquidity constraints in {}ms!",
                counter,
                now.elapsed().as_millis()
            );
        }
        time::sleep(Duration::from_secs(60)).await;
    }
}
