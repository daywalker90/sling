use std::{
    cmp::{max, min},
    collections::HashMap,
    time::Duration,
};

use anyhow::{Error, anyhow};
use cln_plugin::Plugin;
use cln_rpc::{
    model::{requests::SendpayRoute, responses::ListpeerchannelsChannels},
    primitives::{Amount, PublicKey, ShortChannelId, ShortChannelIdDir},
};
use sling::{Job, SatDirection};
use tokio::time::{self, Instant};

use crate::{
    dijkstra::dijkstra,
    get_remote_feeppm_effective,
    model::{Config, JobMessage, PayResolveInfo, PluginState, PubKeyBytes, TaskIdentifier},
    response::{sendpay_response, waitsendpay_response},
    util::{
        feeppm_effective,
        feeppm_effective_from_amts,
        get_normal_channel_from_listpeerchannels,
        get_payment_secret,
        get_preimage_paymend_hash_pair,
        get_total_htlc_count,
        is_channel_normal,
        my_sleep,
    },
    wait_for_gossip,
};

#[allow(clippy::too_many_lines)]
pub async fn sling(
    job: &Job,
    task_ident: TaskIdentifier,
    plugin: Plugin<PluginState>,
) -> Result<u64, Error> {
    wait_for_gossip(plugin.clone(), &task_ident).await?;

    let mut success_route: Option<Vec<SendpayRoute>> = None;
    let mut rebalanced_msat = 0;
    'outer: loop {
        let now = Instant::now();
        let task;
        {
            let tasks = plugin.state().tasks.lock();
            task = tasks
                .get_task(&task_ident)
                .ok_or_else(|| anyhow!("no task found"))?
                .clone();
        }
        if task.should_stop() {
            log::info!("{task_ident}: Stopped job!");
            let mut tasks = plugin.state().tasks.lock();
            tasks.set_state(&task_ident, JobMessage::Stopped);
            tasks.set_active(&task_ident, false);
            break;
        }

        let config = plugin.state().config.lock().clone();

        let temp_chan_bans = plugin.state().temp_chan_bans.lock().clone();
        let bad_fwd_nodes = plugin.state().bad_fwd_nodes.lock().clone();
        let peer_channels = plugin.state().peer_channels.lock().clone();

        if let Some(r) = health_check(
            plugin.clone(),
            &config,
            &peer_channels,
            &task_ident,
            job,
            task.other_pubkey,
            &temp_chan_bans,
            &bad_fwd_nodes,
        )
        .await?
        {
            if r {
                continue 'outer;
            }
            break 'outer;
        }

        plugin
            .state()
            .tasks
            .lock()
            .set_state(&task_ident, JobMessage::Rebalancing);

        let mut excepts = build_except_chans(&temp_chan_bans, &config, job);

        let actual_candidates = build_candidatelist(
            &plugin,
            &peer_channels,
            task.get_identifier(),
            job,
            &excepts,
            &bad_fwd_nodes,
            &config,
        )?;

        log::debug!(
            "{}: Candidates: {}",
            task,
            actual_candidates
                .iter()
                .map(std::string::ToString::to_string)
                .collect::<Vec<String>>()
                .join(", ")
        );
        if !temp_chan_bans.is_empty() {
            log::debug!(
                "{}: Tempbans: {}",
                task,
                plugin
                    .state()
                    .temp_chan_bans
                    .lock()
                    .clone()
                    .keys()
                    .map(std::string::ToString::to_string)
                    .collect::<Vec<String>>()
                    .join(", ")
            );
        }
        if !config.exclude_chans_pull.is_empty() {
            log::trace!(
                "{}: exclude_pull_chans: {}",
                task,
                config
                    .exclude_chans_pull
                    .iter()
                    .map(std::string::ToString::to_string)
                    .collect::<Vec<String>>()
                    .join(", ")
            );
        }
        if !config.exclude_chans_push.is_empty() {
            log::trace!(
                "{}: exclude_push_chans: {}",
                task,
                config
                    .exclude_chans_push
                    .iter()
                    .map(std::string::ToString::to_string)
                    .collect::<Vec<String>>()
                    .join(", ")
            );
        }
        if actual_candidates.is_empty() {
            log::info!(
                "{task}: No candidates found. Adjust out_ppm or wait for liquidity. Sleeping...",
            );
            plugin
                .state()
                .tasks
                .lock()
                .set_state(task.get_identifier(), JobMessage::NoCandidates);
            if job.onceamount_msat.is_some() {
                time::sleep(Duration::from_secs(1)).await;
                break 'outer;
            }
            success_route = None;
            my_sleep(plugin.clone(), 600, &task_ident).await;
            continue 'outer;
        }

        let route = {
            let nr = next_route(
                &plugin,
                &config,
                &peer_channels,
                job,
                &mut excepts,
                &task_ident,
                &mut success_route,
                &actual_candidates,
            );
            match nr {
                Ok(r) if !r.is_empty() => r,
                res => {
                    log::info!("{task_ident}: could not find a dijkstra route. Sleeping...");
                    {
                        let mut tasks = plugin.state().tasks.lock();
                        if res.is_ok()
                            || tasks
                                .get_task(&task_ident)
                                .is_none_or(|t| t.get_state() != JobMessage::ChanNotInGraph)
                        {
                            tasks.set_state(&task_ident, JobMessage::NoRoute);
                        }
                    }
                    if job.onceamount_msat.is_some() {
                        time::sleep(Duration::from_secs(1)).await;
                        break 'outer;
                    }
                    success_route = None;
                    my_sleep(plugin.clone(), 600, &task_ident).await;
                    continue 'outer;
                }
            }
        };

        let fee_ppm_effective = feeppm_effective_from_amts(
            Amount::msat(&route.first().unwrap().amount_msat.unwrap()),
            Amount::msat(&route.last().unwrap().amount_msat.unwrap()),
        );
        log::info!(
            "{}: Found {}ppm route with {} hops. Total: {}ms",
            task_ident,
            fee_ppm_effective,
            route.len() - 1,
            now.elapsed().as_millis()
        );

        {
            let alias_map = plugin.state().alias_peer_map.lock();
            for r in &route {
                log::debug!(
                    "{}: route: {} {:4} {:17} {}",
                    task_ident,
                    Amount::msat(&r.amount_msat.unwrap()),
                    r.delay.unwrap(),
                    r.channel.unwrap().to_string(),
                    alias_map
                        .get(&r.id.unwrap())
                        .unwrap_or(&r.id.unwrap().to_string()),
                );
            }
        }

        if fee_ppm_effective > job.maxppm {
            log::info!("{task_ident}: route not cheap enough! Sleeping...");
            plugin
                .state()
                .tasks
                .lock()
                .set_state(&task_ident, JobMessage::TooExp);
            my_sleep(plugin.clone(), 600, &task_ident).await;
            success_route = None;
            continue 'outer;
        }

        let (preimage, payment_hash) = get_preimage_paymend_hash_pair();
        let payment_secret = get_payment_secret();

        let last_scid = route.last().unwrap().channel.unwrap();

        let last_hop = if let Some(l_hop) = peer_channels.get(&last_scid) {
            Some(l_hop)
        } else {
            let mut find_hop = None;
            for channel in peer_channels.values() {
                if let Some(alias) = &channel.alias {
                    if let Some(r_alias) = alias.remote {
                        if r_alias == last_scid {
                            if find_hop.is_some() {
                                let mut tasks = plugin.state().tasks.lock();
                                tasks.set_state(&task_ident, JobMessage::Error);
                                tasks.set_active(&task_ident, false);
                                log::warn!(
                                    "{task_ident}: Found multiple matching last hops via alias"
                                );
                                break 'outer;
                            }
                            find_hop = Some(channel);
                        }
                    }
                }
            }
            find_hop
        };

        if last_hop.is_none() {
            let mut tasks = plugin.state().tasks.lock();
            tasks.set_state(&task_ident, JobMessage::Error);
            tasks.set_active(&task_ident, false);
            log::warn!("{task_ident}: Could not find last hop");
            break 'outer;
        }

        let pay_resolve_info = PayResolveInfo {
            preimage,
            payment_secret,
            incoming_scid: last_hop.unwrap().short_channel_id.unwrap(),
            incoming_alias: last_hop.unwrap().alias.as_ref().and_then(|a| a.local),
            amount_msat: route.last().unwrap().amount_msat.unwrap().msat(),
        };

        let send_response = match sendpay_response(
            plugin.clone(),
            &config,
            payment_hash,
            pay_resolve_info,
            &task_ident,
            job,
            &route,
            &mut success_route,
        )
        .await
        {
            Ok(o) => {
                if let Some(resp) = o {
                    resp
                } else {
                    continue;
                }
            }
            Err(e) => {
                let mut tasks = plugin.state().tasks.lock();
                tasks.set_state(&task_ident, JobMessage::Error);
                tasks.set_active(&task_ident, false);
                log::warn!("{e}");
                break 'outer;
            }
        };
        log::info!(
            "{}: Sent on route. Total: {}ms",
            task_ident,
            now.elapsed().as_millis()
        );

        match waitsendpay_response(
            plugin.clone(),
            &config,
            send_response.payment_hash,
            &task_ident,
            now,
            job,
            &route,
            &mut success_route,
        )
        .await
        {
            Ok(o) => {
                rebalanced_msat += o;
                if job.onceamount_msat.is_some() {
                    break 'outer;
                }
                time::sleep(Duration::from_secs(1)).await;
            }
            Err(e) => {
                let mut tasks = plugin.state().tasks.lock();
                tasks.set_state(&task_ident, JobMessage::Error);
                tasks.set_active(&task_ident, false);
                log::warn!("{e}");
                break 'outer;
            }
        }
    }
    plugin
        .state()
        .tasks
        .lock()
        .get_task_mut(&task_ident)
        .ok_or_else(|| anyhow!("no task found"))?
        .parallel_ban = None;

    Ok(rebalanced_msat)
}

fn build_except_chans(
    tempbans: &HashMap<ShortChannelId, u64>,
    config: &Config,
    job: &Job,
) -> Vec<ShortChannelIdDir> {
    let mut excepts = Vec::new();
    for scid in tempbans.keys() {
        excepts.push(ShortChannelIdDir {
            short_channel_id: *scid,
            direction: 0,
        });
        excepts.push(ShortChannelIdDir {
            short_channel_id: *scid,
            direction: 1,
        });
    }
    match job.sat_direction {
        SatDirection::Pull => {
            for scid in &config.exclude_chans_pull {
                excepts.push(ShortChannelIdDir {
                    short_channel_id: *scid,
                    direction: 0,
                });
                excepts.push(ShortChannelIdDir {
                    short_channel_id: *scid,
                    direction: 1,
                });
            }
        }
        SatDirection::Push => {
            for scid in &config.exclude_chans_push {
                excepts.push(ShortChannelIdDir {
                    short_channel_id: *scid,
                    direction: 0,
                });
                excepts.push(ShortChannelIdDir {
                    short_channel_id: *scid,
                    direction: 1,
                });
            }
        }
    }

    excepts
}

pub(crate) fn is_prev_route_allowed(
    prev_route: &[SendpayRoute],
    excepts: &[ShortChannelIdDir],
    config: &Config,
) -> bool {
    if prev_route.iter().any(|hop| {
        hop.id.is_some_and(|id| {
            config
                .exclude_peers
                .contains(&PubKeyBytes::from_pubkey(&id))
        })
    }) {
        return false;
    }
    if prev_route.len() > 2 {
        for hop in &prev_route[1..prev_route.len() - 1] {
            if let Some(scid) = hop.channel {
                if excepts.iter().any(|e| e.short_channel_id == scid) {
                    return false;
                }
            }
        }
    }
    true
}

#[allow(clippy::too_many_arguments)]
fn next_route(
    plugin: &Plugin<PluginState>,
    config: &Config,
    peer_channels: &HashMap<ShortChannelId, ListpeerchannelsChannels>,
    job: &Job,
    excepts: &mut Vec<ShortChannelIdDir>,
    task_ident: &TaskIdentifier,
    success_route: &mut Option<Vec<SendpayRoute>>,
    actual_candidates: &[ShortChannelId],
) -> Result<Vec<SendpayRoute>, Error> {
    let graph = plugin.state().graph.lock();

    let mut tasks = plugin.state().tasks.lock();
    let mut task_bans = tasks.get_parallelbans(task_ident.get_chan_id())?;
    let task = tasks
        .get_task_mut(task_ident)
        .ok_or_else(|| anyhow!("no task found"))?;

    let mut route = Vec::new();
    if let Some(prev_route) = success_route {
        if is_prev_route_allowed(prev_route, excepts, config)
            && match job.sat_direction {
                SatDirection::Pull => actual_candidates.iter().any(|c| {
                    c == &prev_route.first().unwrap().channel.unwrap()
                        || peer_channels
                            .get(c)
                            .and_then(|chan| {
                                chan.alias.as_ref().and_then(|alias| {
                                    alias.local.map(|local_alias| {
                                        local_alias == prev_route.first().unwrap().channel.unwrap()
                                    })
                                })
                            })
                            .unwrap_or(false)
                }),
                SatDirection::Push => actual_candidates.iter().any(|c| {
                    c == &prev_route.last().unwrap().channel.unwrap()
                        || peer_channels
                            .get(c)
                            .and_then(|chan| {
                                chan.alias.as_ref().and_then(|alias| {
                                    alias.remote.map(|remote_alias| {
                                        remote_alias == prev_route.last().unwrap().channel.unwrap()
                                    })
                                })
                            })
                            .unwrap_or(false)
                }),
            }
        {
            route.clone_from(prev_route);
        } else {
            *success_route = None;
        }
    }

    if success_route.is_none() {
        if let Some(pb) = task.parallel_ban {
            task_bans.remove(&pb);
        }
        task.parallel_ban = None;

        excepts.extend(task_bans);

        let liquidity = plugin.state().liquidity.lock();

        route = dijkstra(
            config,
            &graph,
            job,
            task,
            actual_candidates,
            excepts,
            &liquidity,
        )?;
    }
    if route.len() >= 3 {
        let route_claim_chan = route[route.len() / 2].channel.unwrap();
        let route_claim_peer = route[(route.len() / 2) - 1].id.unwrap();
        if let Ok((dir_chan, dir_chan_state)) = graph.get_state_no_direction(
            &PubKeyBytes::from_pubkey(&route_claim_peer),
            route_claim_chan,
        ) {
            if dir_chan_state.source != config.pubkey_bytes
                && dir_chan_state.destination != config.pubkey_bytes
            {
                task.parallel_ban = Some(dir_chan);
            } else {
                task.parallel_ban = None;
            }
        } else {
            task.parallel_ban = None;
        }
    } else {
        task.parallel_ban = None;
    }
    Ok(route)
}

#[allow(clippy::too_many_lines)]
#[allow(clippy::too_many_arguments)]
async fn health_check(
    plugin: Plugin<PluginState>,
    config: &Config,
    peer_channels: &HashMap<ShortChannelId, ListpeerchannelsChannels>,
    task_ident: &TaskIdentifier,
    job: &Job,
    other_peer: PubKeyBytes,
    temp_chan_bans: &HashMap<ShortChannelId, u64>,
    bad_fwd_nodes: &HashMap<PublicKey, u64>,
) -> Result<Option<bool>, Error> {
    let channel =
        match get_normal_channel_from_listpeerchannels(peer_channels, task_ident.get_chan_id()) {
            Ok(o) => o,
            Err(e) => {
                log::warn!("{task_ident}: {e}. Stopping Job.");
                let mut tasks = plugin.state().tasks.lock();
                tasks.set_state(task_ident, JobMessage::ChanNotNormal);
                tasks.set_active(task_ident, false);
                let task = tasks.get_task_mut(task_ident);
                if let Some(t) = task {
                    t.stop();
                }
                return Err(e);
            }
        };

    let available_msat = match job.sat_direction {
        SatDirection::Pull => Amount::msat(
            &channel
                .receivable_msat
                .ok_or_else(|| anyhow!("{task_ident}: channel is missing receivable_msat"))?,
        ),
        SatDirection::Push => Amount::msat(
            &channel
                .spendable_msat
                .ok_or_else(|| anyhow!("{task_ident}: channel is missing spendable_msat"))?,
        ),
    };

    if job.is_balanced(&channel, &task_ident.get_chan_id())? || available_msat < job.amount_msat {
        log::info!("{task_ident}: already balanced. Taking a break...");
        plugin
            .state()
            .tasks
            .lock()
            .set_state(task_ident, JobMessage::Balanced);
        my_sleep(plugin.clone(), 600, task_ident).await;
        Ok(Some(true))
    } else if get_total_htlc_count(&channel) > config.max_htlc_count {
        log::info!(
            "{}: already more than {} pending htlcs. Taking a break...",
            task_ident,
            config.max_htlc_count
        );
        plugin
            .state()
            .tasks
            .lock()
            .set_state(task_ident, JobMessage::HTLCcapped);
        my_sleep(plugin.clone(), 10, task_ident).await;
        Ok(Some(true))
    } else if let Some(p) = peer_channels
        .values()
        .find(|x| x.peer_id == other_peer.to_pubkey())
    {
        if !p.peer_connected {
            log::info!("{task_ident}: not connected. Taking a break...");
            plugin
                .state()
                .tasks
                .lock()
                .set_state(task_ident, JobMessage::Disconnected);
            my_sleep(plugin.clone(), 60, task_ident).await;
            Ok(Some(true))
        } else if temp_chan_bans.contains_key(&task_ident.get_chan_id()) {
            log::info!("{task_ident}: Job peer channel not ready. Taking a break...");
            plugin
                .state()
                .tasks
                .lock()
                .set_state(task_ident, JobMessage::PeerNotReady);
            my_sleep(plugin.clone(), 20, task_ident).await;
            Ok(Some(true))
        } else if job.sat_direction == SatDirection::Pull
            && bad_fwd_nodes.contains_key(&other_peer.to_pubkey())
        {
            log::info!("{task_ident}: Job peer node not ready. Taking a break...");
            plugin
                .state()
                .tasks
                .lock()
                .set_state(task_ident, JobMessage::PeerBad);
            my_sleep(plugin.clone(), 60, task_ident).await;
            Ok(Some(true))
        } else {
            Ok(None)
        }
    } else {
        let mut tasks = plugin.state().tasks.lock();
        tasks.set_state(task_ident, JobMessage::PeerNotFound);
        tasks.set_active(task_ident, false);
        log::warn!("{task_ident}: peer not found. Stopping job.");
        Ok(Some(false))
    }
}

#[allow(clippy::too_many_lines)]
fn build_candidatelist(
    plugin: &Plugin<PluginState>,
    peer_channels: &HashMap<ShortChannelId, ListpeerchannelsChannels>,
    task_ident: &TaskIdentifier,
    job: &Job,
    excepts: &[ShortChannelIdDir],
    bad_fwd_nodes: &HashMap<PublicKey, u64>,
    config: &Config,
) -> Result<Vec<ShortChannelId>, Error> {
    let blockheight = *plugin.state().blockheight.lock();
    let mut candidatelist = Vec::<ShortChannelId>::new();
    let custom_candidates = job.get_candidates();

    let depleteuptopercent = job.get_depleteuptopercent(config.depleteuptopercent);
    let depleteuptoamount = job.get_depleteuptoamount_msat(config.depleteuptoamount);
    let min_liquidity_target = job.amount_msat.checked_add(10_000_000).ok_or_else(|| {
        anyhow!(
            "{task_ident}: job amount_msat ({}) overflowed liquidity target",
            job.amount_msat
        )
    })?;

    for channel in peer_channels.values() {
        let Some(scid) = channel.short_channel_id else {
            log::trace!(
                "{}: build_candidatelist: channel with {} has no short_channel_id",
                task_ident,
                channel.peer_id
            );
            continue;
        };
        let Some(direction) = channel.direction else {
            log::trace!("{task_ident}: build_candidatelist: {scid} is missing direction");
            continue;
        };

        if scid == task_ident.get_chan_id() {
            continue;
        }

        if !custom_candidates.is_empty() {
            if custom_candidates.contains(&scid) {
                log::trace!("{task_ident}: build_candidatelist: found custom candidate {scid}");
            } else {
                continue;
            }
        }

        match job.sat_direction {
            SatDirection::Pull => {
                let scid_dir = ShortChannelIdDir {
                    short_channel_id: scid,
                    direction,
                };
                if excepts.contains(&scid_dir) {
                    log::trace!("{task_ident}: build_candidatelist: {scid_dir} is in excepts");
                    continue;
                }
            }
            SatDirection::Push => {
                let scid_dir = ShortChannelIdDir {
                    short_channel_id: scid,
                    direction: direction ^ 1,
                };
                if excepts.contains(&scid_dir) {
                    log::trace!("{task_ident}: build_candidatelist: {scid_dir} is in excepts");
                    continue;
                }
                if bad_fwd_nodes.contains_key(&channel.peer_id) {
                    log::trace!(
                        "{task_ident}: build_candidatelist: {} is a bad fwd node",
                        channel.peer_id
                    );
                    continue;
                }
            }
        }

        if let Err(e) = is_channel_normal(channel) {
            log::trace!("{task_ident}: build_candidatelist: {scid} is not normal: {e}");
            continue;
        }

        if !channel.peer_connected {
            log::trace!("{task_ident}: build_candidatelist: {scid} is not connected");
            continue;
        }

        let min_blockheight = blockheight.saturating_sub(config.candidates_min_age);
        if scid.block() > min_blockheight {
            log::trace!(
                "{task_ident}: build_candidatelist: {scid} is too new: {}>{min_blockheight}",
                scid.block()
            );
            continue;
        }

        let chan_in_ppm = match get_remote_feeppm_effective(channel, job.amount_msat) {
            Ok(o) => o,
            Err(e) => {
                log::trace!(
                    "{task_ident}: build_candidatelist: could not get remote feeppm for {scid}: {e}"
                );
                continue;
            }
        };

        let (Some(to_us_msat), Some(total_msat), Some(fee_prop), Some(fee_base)) = (
            channel.to_us_msat,
            channel.total_msat,
            channel.fee_proportional_millionths,
            channel.fee_base_msat,
        ) else {
            log::trace!("{task_ident}: build_candidatelist: {scid} is missing balance/fee fields");
            continue;
        };
        let to_us_msat = Amount::msat(&to_us_msat);
        let total_msat = Amount::msat(&total_msat);
        let Ok(fee_base_u32) = u32::try_from(Amount::msat(&fee_base)) else {
            log::trace!("{task_ident}: build_candidatelist: {scid} fee_base_msat exceeds u32::MAX");
            continue;
        };
        let chan_out_ppm = feeppm_effective(fee_prop, fee_base_u32, job.amount_msat);

        match job.sat_direction {
            SatDirection::Pull => {
                let Some(spendable_msat) = channel.spendable_msat.map(|a| a.msat()) else {
                    log::trace!("{task_ident}: build_candidatelist: {scid} missing spendable_msat");
                    continue;
                };
                if spendable_msat < job.amount_msat {
                    log::trace!(
                        "{task_ident}: build_candidatelist: {scid} spendable_msat too low: \
                        {spendable_msat}<{}",
                        job.amount_msat
                    );
                    continue;
                }
                let liquidity_target = max(
                    min_liquidity_target,
                    min(
                        (depleteuptopercent * total_msat as f64) as u64,
                        depleteuptoamount,
                    ),
                );
                if to_us_msat <= liquidity_target {
                    log::trace!(
                        "{task_ident}: build_candidatelist: {scid} does not have enough \
                        liquidity: {to_us_msat}<={liquidity_target}"
                    );
                    continue;
                }
                if let Some(outppm) = job.outppm {
                    if chan_out_ppm > outppm {
                        log::trace!(
                            "{task_ident}: build_candidatelist: {scid} outppm is too \
                            high: {chan_out_ppm}>{outppm}"
                        );
                        continue;
                    }
                }
            }
            SatDirection::Push => {
                let Some(receivable_msat) = channel.receivable_msat.map(|a| a.msat()) else {
                    log::trace!(
                        "{task_ident}: build_candidatelist: {scid} missing receivable_msat"
                    );
                    continue;
                };
                if receivable_msat < job.amount_msat {
                    log::trace!(
                        "{task_ident}: build_candidatelist: {scid} receivable_msat too low: \
                        {receivable_msat}<{}",
                        job.amount_msat
                    );
                    continue;
                }
                let liquidity_target = max(
                    min_liquidity_target,
                    min(
                        (depleteuptopercent * total_msat as f64) as u64,
                        depleteuptoamount,
                    ),
                );
                let Some(remote_msat) = total_msat.checked_sub(to_us_msat) else {
                    log::warn!(
                        "{task_ident}: build_candidatelist: {scid} to_us_msat ({to_us_msat}) \
                        exceeds total_msat ({total_msat})"
                    );
                    continue;
                };
                if remote_msat <= liquidity_target {
                    log::trace!(
                        "{task_ident}: build_candidatelist: {scid} does not have enough \
                        liquidity: {remote_msat}<={liquidity_target}"
                    );
                    continue;
                }
                if let Some(outppm) = job.outppm {
                    if chan_out_ppm < outppm {
                        log::trace!(
                            "{task_ident}: build_candidatelist: {scid} outppm is too \
                            low: {chan_out_ppm}<{outppm}"
                        );
                        continue;
                    }
                }
                if chan_in_ppm > u64::from(job.maxppm) {
                    log::trace!(
                        "{}: build_candidatelist: {} inppm is too high: {}>{}",
                        task_ident,
                        scid,
                        chan_in_ppm,
                        job.maxppm
                    );
                    continue;
                }
            }
        }

        if get_total_htlc_count(channel) > config.max_htlc_count {
            log::trace!("{task_ident}: build_candidatelist: {scid} has too many pending htlcs");
            continue;
        }

        candidatelist.push(scid);
    }

    Ok(candidatelist)
}
