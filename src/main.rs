use cln_rpc::{ClnRpc, model::requests::GetinfoRequest};
use mimalloc::MiMalloc;

#[global_allocator]
static GLOBAL: MiMalloc = MiMalloc;

use std::{path::Path, time::Duration};

use anyhow::anyhow;
use cln_plugin::{
    Builder,
    RpcMethodBuilder,
    options::{
        ConfigOption,
        DefaultBooleanConfigOption,
        DefaultIntegerConfigOption,
        DefaultStringArrayConfigOption,
        DefaultStringConfigOption,
    },
};
use config::{get_startup_options, setconfig_callback};
use htlc::{block_added, htlc_handler};
use model::{
    Config,
    EXCEPTS_CHANS_FILE_NAME,
    EXCEPTS_PEERS_FILE_NAME,
    FailureReb,
    JOB_FILE_NAME,
    JobMessage,
    PLUGIN_NAME,
    PluginState,
    PubKeyBytes,
    ShortChannelIdDirState,
    SuccessReb,
    Task,
};
use notifications::shutdown_handler;
use rpc_sling::{
    slingdeletejob,
    slingexceptchan,
    slingexceptpeer,
    slinggo,
    slingjob,
    slingjobsettings,
    slingonce,
    slingstop,
    slingversion,
};
use serde_json::json;
use stats::slingstats;
use tokio::{self, time};
use util::{
    feeppm_effective_from_amts,
    get_normal_channel_from_listpeerchannels,
    get_remote_feeppm_effective,
    my_sleep,
    read_except_chans,
    read_except_peers,
    read_jobs,
    read_jobs_raw,
    read_liquidity,
    wait_for_gossip,
    write_excepts,
    write_job,
};

mod config;
mod dijkstra;
mod errors;
mod gossip;
mod htlc;
mod model;
mod notifications;
mod parse;
mod response;
mod rpc_sling;
mod slings;
mod stats;
mod tasks;
mod util;

#[cfg(test)]
mod tests;

const OPT_REFRESH_ALIASMAP_INTERVAL: &str = "sling-refresh-aliasmap-interval";
const OPT_RESET_LIQUIDITY_INTERVAL: &str = "sling-reset-liquidity-interval";
const OPT_DEPLETEUPTOPERCENT: &str = "sling-depleteuptopercent";
const OPT_DEPLETEUPTOAMOUNT: &str = "sling-depleteuptoamount";
const OPT_MAXHOPS: &str = "sling-maxhops";
const OPT_CANDIDATES_MIN_AGE: &str = "sling-candidates-min-age";
const OPT_PARALLELJOBS: &str = "sling-paralleljobs";
const OPT_TIMEOUTPAY: &str = "sling-timeoutpay";
const OPT_MAX_HTLC_COUNT: &str = "sling-max-htlc-count";
const OPT_STATS_DELETE_FAILURES_AGE: &str = "sling-stats-delete-failures-age";
const OPT_STATS_DELETE_FAILURES_SIZE: &str = "sling-stats-delete-failures-size";
const OPT_STATS_DELETE_SUCCESSES_AGE: &str = "sling-stats-delete-successes-age";
const OPT_STATS_DELETE_SUCCESSES_SIZE: &str = "sling-stats-delete-successes-size";
const OPT_INFORM_LAYERS: &str = "sling-inform-layers";
const OPT_AUTOGO: DefaultBooleanConfigOption = ConfigOption::new_bool_with_default(
    "sling-autogo",
    false,
    "Start all jobs when `sling` starts. Default is `false`.",
);

fn main() -> Result<(), anyhow::Error> {
    // SAFETY: Called on the main thread before spawning the Tokio runtime worker threads.
    unsafe {
        std::env::set_var(
            "CLN_PLUGIN_LOG",
            "cln_plugin=info,cln_rpc=info,sling=trace,debug",
        );
    }
    log_panics::init();
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(async_main())
}

#[allow(clippy::too_many_lines)]
async fn async_main() -> Result<(), anyhow::Error> {
    let state;
    let confplugin;
    let opt_refresh_aliasmap_interval: DefaultIntegerConfigOption =
        ConfigOption::new_i64_with_default(
            OPT_REFRESH_ALIASMAP_INTERVAL,
            3600,
            "Interval in seconds to refresh node aliases. Default is `3600`.",
        )
        .dynamic();
    let opt_reset_liquidity_interval: DefaultIntegerConfigOption =
        ConfigOption::new_i64_with_default(
            OPT_RESET_LIQUIDITY_INTERVAL,
            360,
            "Interval in minutes to reset liquidity knowledge (minimum `1`). Default is `360`.",
        )
        .dynamic();
    let opt_depleteuptopercent: DefaultStringConfigOption = ConfigOption::new_str_with_default(
        OPT_DEPLETEUPTOPERCENT,
        "0.2",
        "Minimum fraction of capacity to keep on candidate channels (`0` to `<1`). Default is `0.2`.",
    )
    .dynamic();
    let opt_depleteuptoamount: DefaultIntegerConfigOption = ConfigOption::new_i64_with_default(
        OPT_DEPLETEUPTOAMOUNT,
        2_000_000,
        "Minimum amount in sats to keep on candidate channels. Default is `2000000`.",
    )
    .dynamic();
    let opt_maxhops: DefaultIntegerConfigOption = ConfigOption::new_i64_with_default(
        OPT_MAXHOPS,
        8,
        "Maximum number of hops in a route (`1` to `19`). Default is `8`.",
    )
    .dynamic();
    let opt_candidates_min_age: DefaultIntegerConfigOption = ConfigOption::new_i64_with_default(
        OPT_CANDIDATES_MIN_AGE,
        0,
        "Minimum age of candidate channels in blocks. Default is `0`.",
    )
    .dynamic();
    let opt_paralleljobs: DefaultIntegerConfigOption = ConfigOption::new_i64_with_default(
        OPT_PARALLELJOBS,
        1,
        "Number of parallel routes for a job. Default is `1`.",
    )
    .dynamic();
    let opt_timeoutpay: DefaultIntegerConfigOption = ConfigOption::new_i64_with_default(
        OPT_TIMEOUTPAY,
        120,
        "Seconds to wait for a rebalance before trying the next route. Default is `120`.",
    )
    .dynamic();
    let opt_max_htlc_count: DefaultIntegerConfigOption = ConfigOption::new_i64_with_default(
        OPT_MAX_HTLC_COUNT,
        5,
        "Maximum pending HTLCs allowed in job and candidate channels. Default is `5`.",
    )
    .dynamic();
    let opt_stats_delete_failures_age: DefaultIntegerConfigOption =
        ConfigOption::new_i64_with_default(
            OPT_STATS_DELETE_FAILURES_AGE,
            30,
            "Maximum age of failure stats in days. Default is `30`.",
        )
        .dynamic();
    let opt_stats_delete_failures_size: DefaultIntegerConfigOption =
        ConfigOption::new_i64_with_default(
            OPT_STATS_DELETE_FAILURES_SIZE,
            10000,
            "Maximum number of failure stats per channel. Default is `10000`.",
        )
        .dynamic();
    let opt_stats_delete_successes_age: DefaultIntegerConfigOption =
        ConfigOption::new_i64_with_default(
            OPT_STATS_DELETE_SUCCESSES_AGE,
            30,
            "Maximum age of success stats in days. Default is `30`.",
        )
        .dynamic();
    let opt_stats_delete_successes_size: DefaultIntegerConfigOption =
        ConfigOption::new_i64_with_default(
            OPT_STATS_DELETE_SUCCESSES_SIZE,
            10000,
            "Maximum number of success stats per channel. Default is `10000`.",
        )
        .dynamic();
    let opt_inform_layers: DefaultStringArrayConfigOption = ConfigOption::new_str_arr_with_default(
        OPT_INFORM_LAYERS,
        "xpay",
        "Askrene layers to update with failed rebalance data. \
         Pass this option multiple times for multiple layers. Default is `xpay`.",
    );
    match Builder::new(tokio::io::stdin(), tokio::io::stdout())
        .hook_typed("htlc_accepted", htlc_handler)
        .subscribe("block_added", block_added)
        .option(opt_refresh_aliasmap_interval)
        .option(opt_reset_liquidity_interval)
        .option(opt_depleteuptopercent)
        .option(opt_depleteuptoamount)
        .option(opt_maxhops)
        .option(opt_candidates_min_age)
        .option(opt_paralleljobs)
        .option(opt_timeoutpay)
        .option(opt_max_htlc_count)
        .option(opt_stats_delete_failures_age)
        .option(opt_stats_delete_failures_size)
        .option(opt_stats_delete_successes_age)
        .option(opt_stats_delete_successes_size)
        .option(opt_inform_layers)
        .option(OPT_AUTOGO)
        .setconfig_callback(setconfig_callback)
        .rpcmethod_from_builder(
            RpcMethodBuilder::new(&(PLUGIN_NAME.to_string() + "-job"), slingjob)
                .description("Add a rebalance job for a channel.")
                .usage(
                    "-k scid direction amount maxppm [outppm] [target] [maxhops] \
                [candidates] [depleteuptopercent] [depleteuptoamount] [paralleljobs]",
                ),
        )
        .rpcmethod_from_builder(
            RpcMethodBuilder::new(
                &(PLUGIN_NAME.to_string() + "-jobsettings"),
                slingjobsettings,
            )
            .description("Show settings for one or all `sling` jobs.")
            .usage("[scid]"),
        )
        .rpcmethod_from_builder(
            RpcMethodBuilder::new(&(PLUGIN_NAME.to_string() + "-deletejob"), slingdeletejob)
                .description("Stop and delete one or all `sling` jobs.")
                .usage("job [delete_stats]"),
        )
        .rpcmethod_from_builder(
            RpcMethodBuilder::new(&(PLUGIN_NAME.to_string() + "-go"), slinggo)
                .description("Start one or all `sling` jobs.")
                .usage("[scid]"),
        )
        .rpcmethod_from_builder(
            RpcMethodBuilder::new(&(PLUGIN_NAME.to_string() + "-stop"), slingstop)
                .description("Stop one or all `sling` jobs.")
                .usage("[scid]"),
        )
        .rpcmethod_from_builder(
            RpcMethodBuilder::new(&(PLUGIN_NAME.to_string() + "-once"), slingonce)
                .description("Run a one-time rebalance for an exact amount.")
                .usage(
                    "-k scid direction amount maxppm onceamount [outppm] [maxhops] \
        [candidates] [depleteuptopercent] [depleteuptoamount] [paralleljobs]",
                ),
        )
        .rpcmethod_from_builder(
            RpcMethodBuilder::new(&(PLUGIN_NAME.to_string() + "-stats"), slingstats)
                .description("Show rebalance stats for one or all channels.")
                .usage("[scid] [json]"),
        )
        .rpcmethod_from_builder(
            RpcMethodBuilder::new(&(PLUGIN_NAME.to_string() + "-except-chan"), slingexceptchan)
                .description("Manage channels that all jobs avoid.")
                .usage("command [scid]"),
        )
        .rpcmethod_from_builder(
            RpcMethodBuilder::new(&(PLUGIN_NAME.to_string() + "-except-peer"), slingexceptpeer)
                .description("Manage peers that all jobs avoid.")
                .usage("command [id]"),
        )
        .rpcmethod(
            &(PLUGIN_NAME.to_string() + "-version"),
            "Print the `sling` plugin version.",
            slingversion,
        )
        .subscribe("shutdown", shutdown_handler)
        .dynamic()
        .configure()
        .await?
    {
        Some(plugin) => {
            let rpc_path = Path::new(&plugin.configuration().lightning_dir)
                .join(plugin.configuration().rpc_file);
            let mut rpc = match ClnRpc::new(&rpc_path).await {
                Ok(o) => o,
                Err(e) => return plugin.disable(format!("{e}").as_str()).await,
            };
            let sling_dir = Path::new(&plugin.configuration().lightning_dir).join(PLUGIN_NAME);
            let getinfo = match rpc.call_typed(&GetinfoRequest {}).await {
                Ok(o) => o,
                Err(e) => return plugin.disable(format!("{e}").as_str()).await,
            };
            let except_chans = match read_except_chans(&sling_dir).await {
                Ok(o) => o,
                Err(e) => return plugin.disable(format!("{e}").as_str()).await,
            };
            let except_peers = match read_except_peers(&sling_dir).await {
                Ok(o) => o
                    .into_iter()
                    .map(|p| PubKeyBytes::from_pubkey(&p))
                    .collect(),
                Err(e) => return plugin.disable(format!("{e}").as_str()).await,
            };
            let liquidity = match read_liquidity(&sling_dir).await {
                Ok(o) => o,
                Err(e) => return plugin.disable(format!("{e}").as_str()).await,
            };
            let existing_jobs = match read_jobs_raw(&sling_dir).await {
                Ok(o) => o,
                Err(e) => return plugin.disable(format!("{e}").as_str()).await,
            };
            let mut exclude_chans_pull = except_chans.clone();
            let mut exclude_chans_push = except_chans;
            for (scid, job) in &existing_jobs {
                match job.sat_direction {
                    sling::SatDirection::Pull => exclude_chans_pull.insert(*scid),
                    sling::SatDirection::Push => exclude_chans_push.insert(*scid),
                };
            }
            let config = Config::new(
                getinfo.clone(),
                rpc_path,
                sling_dir,
                exclude_chans_pull,
                exclude_chans_push,
                except_peers,
            );
            state = PluginState::new(config, liquidity);
            {
                *state.blockheight.lock() = getinfo.blockheight;
            }
            match get_startup_options(&plugin, state.clone()).await {
                Ok(()) => &(),
                Err(e) => return plugin.disable(format!("{e}").as_str()).await,
            };
            log::info!("read startup options");
            confplugin = plugin;
        }
        None => return Err(anyhow!("Error configuring the plugin!")),
    }
    match confplugin.start(state).await {
        Ok(plugin) => {
            log::debug!("{:?}", plugin.configuration());
            let peersclone = plugin.clone();
            tokio::spawn(async move {
                loop {
                    match tasks::refresh_listpeerchannels_loop(peersclone.clone()).await {
                        Ok(()) => (),
                        Err(e) => log::warn!("Error in refresh_listpeers thread: {e:?}"),
                    }
                    time::sleep(Duration::from_secs(5)).await;
                }
            });
            let channelsclone = plugin.clone();
            tokio::spawn(async move {
                loop {
                    match tasks::refresh_graph(channelsclone.clone()).await {
                        Ok(()) => (),
                        Err(e) => log::warn!("Error in refresh_graph thread: {e:?}"),
                    }
                    time::sleep(Duration::from_secs(5)).await;
                }
            });
            let aliasclone = plugin.clone();
            tokio::spawn(async move {
                loop {
                    match tasks::refresh_aliasmap(aliasclone.clone()).await {
                        Ok(()) => (),
                        Err(e) => log::warn!("Error in refresh_aliasmap thread: {e:?}"),
                    }
                    time::sleep(Duration::from_secs(5)).await;
                }
            });
            let liquidityclone = plugin.clone();
            tokio::spawn(async move {
                loop {
                    match tasks::refresh_liquidity(liquidityclone.clone()).await {
                        Ok(()) => (),
                        Err(e) => log::warn!("Error in refresh_liquidity thread: {e:?}"),
                    }
                    time::sleep(Duration::from_secs(5)).await;
                }
            });
            let tempbanclone = plugin.clone();
            tokio::spawn(async move {
                loop {
                    match tasks::clear_tempbans(tempbanclone.clone()).await {
                        Ok(()) => (),
                        Err(e) => log::warn!("Error in clear_tempbans thread: {e:?}"),
                    }
                    time::sleep(Duration::from_secs(5)).await;
                }
            });
            let clearstatsclone = plugin.clone();
            tokio::spawn(async move {
                loop {
                    match tasks::clear_stats(clearstatsclone.clone()).await {
                        Ok(()) => (),
                        Err(e) => log::warn!("Error in clear_stats thread: {e:?}"),
                    }
                    time::sleep(Duration::from_secs(5)).await;
                }
            });
            if plugin.state().config.lock().has_askrene_ll {
                let askrene_clone = plugin.clone();
                tokio::spawn(async move {
                    loop {
                        match tasks::read_askrene_liquidity(askrene_clone.clone()).await {
                            Ok(()) => (),
                            Err(e) => log::warn!("Error in read_askrene_liquidity thread: {e:?}"),
                        }
                        time::sleep(Duration::from_secs(5)).await;
                    }
                });
            }

            if plugin.option(&OPT_AUTOGO).unwrap() {
                time::sleep(Duration::from_secs(5)).await;
                let _go_res = slinggo(plugin.clone(), json!({})).await;
            }

            plugin.join().await?;
            std::process::exit(0);
        }
        _ => Err(anyhow!("Error starting the plugin!")),
    }
}
