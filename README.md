<table border="0">
  <tr>
    <td>
      <a href="https://github.com/daywalker90/sling/actions/workflows/latest_v26.06.yml">
        <img src="https://github.com/daywalker90/sling/actions/workflows/latest_v26.06.yml/badge.svg?branch=master">
      </a>
    </td>
    <td>
      <a href="https://github.com/daywalker90/sling/actions/workflows/master_v26.06.yml">
        <img src="https://github.com/daywalker90/sling/actions/workflows/master_v26.06.yml/badge.svg?branch=master">
      </a>
    </td>
  </tr>
  <tr>
    <td>
      <a href="https://github.com/daywalker90/sling/actions/workflows/latest_v26.12.yml">
        <img src="https://github.com/daywalker90/sling/actions/workflows/latest_v26.12.yml/badge.svg?branch=master">
      </a>
    </td>
    <td>
      <a href="https://github.com/daywalker90/sling/actions/workflows/master_v26.12.yml">
        <img src="https://github.com/daywalker90/sling/actions/workflows/master_v26.12.yml/badge.svg?branch=master">
      </a>
    </td>
  </tr>
</table>

# sling
A Core Lightning (CLN) plugin that rebalances multiple channels automatically.

* [Installation](#installation)
* [Building](#building)
* [Documentation](#documentation)
* [How to set options](#how-to-set-options)
* [Options](#options)
* [Feedback](#feedback)
* [Thanks](#thanks)

# Installation
For general plugin installation instructions, see the CLN plugins repository [README.md](https://github.com/lightningd/plugins/blob/master/README.md#Installation).

Download release binaries from the [release](https://github.com/daywalker90/sling/releases) page for these platforms:

* `x86_64-linux`
* `armv7-linux` (Raspberry Pi 32-bit)
* `aarch64-linux` (Raspberry Pi 64-bit)
* `universal-apple-darwin` (macOS)

On Linux, run `uname -m` to check your CPU architecture.

# Building
You can build the plugin from source instead of using release binaries.

1. Clone the repository:

   `git clone https://github.com/daywalker90/sling.git`

2. Install a recent Rust toolchain (we recommend [rustup](https://rustup.rs/)).
3. Open the `sling` directory and build the binary:

   `cargo build --release`

Cargo writes the compiled binary to `target/release/sling`.

Note: Official release binaries use the `optimized` profile.

# Documentation

If `sling` is already running, running `lightning-cli plugin start /path/to/sling` does not save liquidity beliefs. Run `lightning-cli plugin stop sling` first.

## Methods

* **`sling-version`**
    * Print the `sling` plugin version.
* **`sling-job`**
    * Add a rebalance job for a channel. See [Pull sats into a channel](#pull-sats-into-a-channel) and [Push sats out of a channel](#push-sats-out-of-a-channel) for details.
* **`sling-jobsettings`** [*`scid`*]
    * List settings for one or all jobs. Output uses the internal representation, which can differ from your input.
    * **`scid`**: Optional `ShortChannelId` of a job.
* **`sling-go`** [*`scid`*]
    * Start all stopped jobs, or start only the job for `scid`.
    * **`scid`**: Optional `ShortChannelId` of a job.
* **`sling-stop`** [*`scid`*]
    * Stop all running jobs, or stop only the job for `scid`. Running jobs can take up to `sling-timeoutpay` seconds to stop.
    * **`scid`**: Optional `ShortChannelId` of a job.
* **`sling-once`**
    * Start a one-time rebalance immediately. See [One time rebalance with exact amount](#one-time-rebalance-with-exact-amount) for details.
* **`sling-stats`** [*`scid`*] [*`json`*]
    * With no arguments, show a readable status overview for all jobs.
    * **`scid`**: Optional `ShortChannelId` of a job for detailed statistics.
    * **`json`**: Optional boolean. Set to `true` for JSON output.
* **`sling-deletejob`** *`job`* [*`delete_stats`*]
    * Stop and remove `job`.
    * **`job`**: `ShortChannelId` of a job, or `all` to delete all jobs.
    * **`delete_stats`**: Optional boolean. Default is `false`. Set to `true` to also delete stats for the deleted jobs.
* **`sling-except-chan`** *`command`* [*`scid`*]
    * Manage channels that all jobs avoid.
    * **`command`**: One of `list` (show current exceptions), `add` (add a `ShortChannelId`), or `remove` (remove an existing `ShortChannelId`).
    * **`scid`**: `ShortChannelId` to `add` or `remove`.
* **`sling-except-peer`** *`command`* [*`id`*]
    * Manage peer nodes that all jobs avoid.
    * **`command`**: One of `list` (show current exceptions), `add` (add a node ID), or `remove` (remove an existing node ID).
    * **`id`**: Node ID to `add` or `remove`.

## Pull sats into a channel
Use `sling-job` to add a job that pulls sats into a channel:

**`sling-job`** `-k` *`scid`* *`direction`* *`amount`* *`maxppm`* [*`outppm`*] [*`target`*] [*`maxhops`*] [*`candidates`*] [*`depleteuptopercent`*] [*`depleteuptoamount`*] [*`paralleljobs`*]

You can omit optional arguments (shown in `[]`), except that you must set `outppm`, `candidates`, or both.

:warning: You must use the `-k keyword=value` format for `sling-job`.

* **`scid`**: `ShortChannelId` of the channel to pull sats into, for example `704776x2087x3`.
* **`direction`**: Set to `pull` to pull sats into `scid`.
* **`amount`**: Amount in sats per rebalance attempt.
* **`maxppm`**: Maximum *effective* fee in ppm for rebalances. `sling` calculates effective fee ppm from `amount`, proportional fee, and base fee.
* **`outppm`**: Maximum *effective* fee in ppm that you charge on candidate channels to pull *from*. `sling` selects only channels charging `<= outppm`.
* **`target`**: Floating-point number from `0` to `1`. When **our** side reaches `target * channel_capacity` (for example `0.7`), the job stays idle. Default is `0.5`.
* **`maxhops`**: Maximum number of hops in a route (`1` to `19`). A hop is any node other than our node. Default is `8`.
* **`candidates`**: Optional list of our `ShortChannelId` values to use as candidate channels, for example `'["704776x2087x5","702776x1087x2"]'`. You can combine this with `outppm`.
* **`depleteuptopercent`**: Minimum fraction of capacity to keep on the **local** side of candidate channels (`0` to `<1`). Default is `0.2`. See [Depleteformula](#depleteformula) and [Options](#options).
* **`depleteuptoamount`**: Minimum amount in sats to keep on the **local** side of candidate channels. Default is `2000000` sats. See [Depleteformula](#depleteformula) and [Options](#options).
* **`paralleljobs`**: Number of parallel routes to run for this job. Keep this at `1` if the route uses the minimum length. Default is `1`. See [Options](#options).

Simple example: Pull sats into `704776x2087x3` in steps of `100000` sats. Pay at most `300` ppm, use only candidates where you charge `0` ppm, and use defaults from [Options](#options) for other parameters:

`sling-job -k scid=704776x2087x3 direction=pull amount=100000 maxppm=300 outppm=0`

Advanced example: Pull sats into `704776x2087x3` in steps of `100000` sats and pay at most `300` ppm. Stay idle when our side reaches `0.8 * channel_capacity`. Use at most `6` hops and only channels `704776x2087x5` and `702776x1087x2` as candidates. Use defaults for other parameters. Because you omit `outppm`, `sling` ignores candidate fees:

`sling-job -k scid=704776x2087x3 direction=pull amount=100000 maxppm=300 target=0.8 maxhops=6 candidates='["704776x2087x5","702776x1087x2"]'`

## Push sats out of a channel
Use `sling-job` to add a job that pushes sats out of a channel:

**`sling-job`** `-k` *`scid`* *`direction`* *`amount`* *`maxppm`* [*`outppm`*] [*`target`*] [*`maxhops`*] [*`candidates`*] [*`depleteuptopercent`*] [*`depleteuptoamount`*] [*`paralleljobs`*]

You can omit optional arguments (shown in `[]`), except that you must set `outppm`, `candidates`, or both.

:warning: You must use the `-k keyword=value` format for `sling-job`.

* **`scid`**: `ShortChannelId` of the channel to push sats out of, for example `704776x2087x3`.
* **`direction`**: Set to `push` to push sats out of `scid`.
* **`amount`**: Amount in sats per rebalance attempt.
* **`maxppm`**: Maximum *effective* fee in ppm for rebalances. `sling` calculates effective fee ppm from `amount`, proportional fee, and base fee.
* **`outppm`**: Minimum *effective* fee in ppm that you charge on candidate channels to push *to*. `sling` selects only channels charging `>= outppm`.
* **`target`**: Floating-point number from `0` to `1`. When **their** side reaches `target * channel_capacity` (for example `0.7`), the job stays idle. Default is `0.5`.
* **`maxhops`**: Maximum number of hops in a route (`1` to `19`). A hop is any node other than our node. Default is `8`.
* **`candidates`**: Optional list of our `ShortChannelId` values to use as candidate channels, for example `'["704776x2087x5","702776x1087x2"]'`. You can combine this with `outppm`.
* **`depleteuptopercent`**: Minimum fraction of capacity to keep on the **remote** side of candidate channels (`0` to `<1`). Default is `0.2`. See [Depleteformula](#depleteformula) and [Options](#options).
* **`depleteuptoamount`**: Minimum amount in sats to keep on the **remote** side of candidate channels. Default is `2000000` sats. See [Depleteformula](#depleteformula) and [Options](#options).
* **`paralleljobs`**: Number of parallel routes to run for this job. Keep this at `1` if the route uses the minimum length. Default is `1`. See [Options](#options).

Simple example: Push sats out of `704776x2087x3` in steps of `100000` sats. Pay at most `300` ppm, use only candidates where you charge `>= 600` ppm, and use defaults from [Options](#options) for other parameters:

`sling-job -k scid=704776x2087x3 direction=push amount=100000 maxppm=300 outppm=600`

Advanced example: Push sats out of `704776x2087x3` in steps of `100000` sats and pay at most `300` ppm. Stay idle when their side reaches `0.8 * channel_capacity`. Use at most `6` hops and only channels `704776x2087x5` and `702776x1087x2` as candidates. Use defaults for other parameters. Because you omit `outppm`, `sling` ignores candidate fees:

`sling-job -k scid=704776x2087x3 direction=push amount=100000 maxppm=300 target=0.8 maxhops=6 candidates='["704776x2087x5","702776x1087x2"]'`

## One time rebalance with exact amount
Use `sling-once` to run a one-time rebalance instead of a continuous job. It works like `sling-job`, but starts immediately and stops after rebalancing `onceamount`. You do not need to run `sling-go` or `sling-stop` for `sling-once`. Restarting the plugin cancels all running `sling-once` jobs.

**`sling-once`** `-k` *`scid`* *`direction`* *`amount`* *`maxppm`* *`onceamount`* [*`outppm`*] [*`maxhops`*] [*`candidates`*] [*`depleteuptopercent`*] [*`depleteuptoamount`*] [*`paralleljobs`*]

You can omit optional arguments (shown in `[]`), except that you must set `outppm`, `candidates`, or both.

:warning: You must use the `-k keyword=value` format for `sling-once`.

Differences from `sling-job`:

* **`onceamount`**: Total amount in sats to rebalance. Must be a multiple of `amount`.
* **`target`**: Not allowed for `sling-once`.

## Depleteformula
`sling` calculates the minimum candidate balance with `min(depleteuptopercent * channel_capacity, depleteuptoamount)`. If you omit either parameter on a job, `sling` uses the global default from [Options](#options).

# How to set options
`sling` is a dynamic plugin with dynamic options. You can start `sling` while CLN runs and change most options at runtime. You have two ways to set options:

1. Pass options when you start the plugin dynamically:

   `lightning-cli -k plugin subcommand=start plugin=/path/to/sling sling-timeoutpay=180`

2. Save options permanently in the CLN config file with [setconfig](https://docs.corelightning.org/reference/lightning-setconfig):

   `lightning-cli setconfig sling-timeoutpay 180`

:warning: While CLN runs, use [setconfig](https://docs.corelightning.org/reference/lightning-setconfig) instead of editing the config file manually. If manual edits shift line numbers while CLN runs, calling `setconfig` crashes CLN.

:warning: If your config file contains `sling` options, make sure CLN loads `sling` at startup. Add `plugin=/path/to/sling` to your config file, or symlink `sling` into your `plugins` directory. Otherwise, CLN refuses to start because it rejects options for unloaded plugins.

You can combine both methods. If you set the same option with both methods, CLN uses the most recent value.

# Options
* `sling-refresh-aliasmap-interval`: Interval in seconds to refresh the node alias cache. Default is `3600` seconds.
* `sling-reset-liquidity-interval`: Interval in minutes to reset liquidity knowledge (minimum `1` minute). Default is `360` minutes.
* `sling-depleteuptopercent`: Minimum fraction of capacity to keep on candidate channels (`0` to `<1`). Default is `0.2`. See [Depleteformula](#depleteformula).
* `sling-depleteuptoamount`: Minimum amount in sats to keep on candidate channels. Default is `2000000` sats. See [Depleteformula](#depleteformula).
* `sling-maxhops`: Maximum number of hops in a route (`1` to `19`). A hop is any node other than our node. Default is `8`.
* `sling-candidates-min-age`: Minimum age of candidate channels in blocks. Default is `0`.
* `sling-paralleljobs`: Number of parallel routes to run for a job. Default is `1`.
* `sling-timeoutpay`: Seconds to wait for a rebalance before trying the next route. Default is `120` seconds.
* `sling-max-htlc-count`: Soft limit for pending HTLCs in participating channels. Set this higher than your highest `paralleljobs` value. Default is `5`.
* `sling-stats-delete-failures-age`: Maximum age of failure stats in days, and time window for `sling-stats`. Default is `30` days. Use `0` to never delete stats by age.
* `sling-stats-delete-successes-age`: Maximum age of success stats in days, and time window for `sling-stats`. Default is `30` days. Use `0` to never delete stats by age.
* `sling-stats-delete-failures-size`: Maximum number of failure stats per channel. Default is `10000`. Use `0` to never delete stats by count.
* `sling-stats-delete-successes-size`: Maximum number of success stats per channel. Default is `10000`. Use `0` to never delete stats by count.
* `sling-inform-layers`: Askrene layers to update with data from failed rebalances. Pass this option multiple times to update multiple layers. Default is `xpay`'s `xpay` layer. Not a dynamic option.
* `sling-autogo`: Set to `true` to start all jobs when `sling` starts. Default is `false`. Not a dynamic option.

# Feedback
Report issues or share feedback on GitHub, or join the [Telegram](https://t.me/+9UKAom1Jam9hYTY6) channel.

# Thanks
Thanks to [cdecker](https://github.com/cdecker) for help with `cln-plugin`, the people in https://t.me/lightningd, and [giovannizotta](https://github.com/giovannizotta) for the original [circular](https://github.com/giovannizotta/circular) plugin.
