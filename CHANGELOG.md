# Changelog

## [4.3.4] - 2026-12-10

### Changed
- Raise MSRV to 1.95, replace `chrono` with `jiff`, and update dependencies, including `parking_lot` `0.13`, `cln-rpc` `0.8`, and `cln-plugin` `0.8`.
- Use `askrene-channel-observation` and read `askrene` layer observations on CLN v26.12+, falling back to `askrene-inform-channel` on older CLN versions.
- `sling-maxhops` and `maxhops`: Set the valid range to `1..=19` non-local hops. One-peer routes now work at `1`. Routes cannot exceed the BOLT 4 limit of 20 hops.
- `sling-reset-liquidity-interval`: Lower the minimum value from `10` to `1` minute. Cap the sleep interval so a 1-minute setting runs every minute.
- Options and docs: Add units and limits to option descriptions (`sling-refresh-aliasmap-interval`, `sling-reset-liquidity-interval`, `sling-maxhops`, `sling-timeoutpay`). Update `README.md` to match option behavior. Fix typos in RPC error messages.

### Fixed
- `sling-stop`: Reject invalid keyword arguments instead of stopping all jobs. Do not count inactive tasks or overwrite their state.
- `sling-job` and `sling-once`: Reject an empty `candidates` array instead of allowing all channels.
- `sling-job` and `sling-go`: Remove stale tasks when you update a job or reduce `paralleljobs`. Remove duplicate channels in `sling-stats`.
- `sling-once` and exclusions: Keep exclusions for active `sling-once` channels when jobs refresh. Load exclusions from `jobs.json` at startup. Keep the error state when a `sling-once` job exits with an error.
- `sling-deletejob`: Handle a missing `jobs.json` file on `sling-deletejob all`. Fix wrong log messages on job removal. Keep static channel exclusions from `excepts.json` when you delete a job.
- `sling-stats`: Fix a summary panic when `peer_channels` is empty. Resolve partner aliases for private channels with SCID aliases. Reject invalid extra arguments.
- `sling-stats` math and timestamps: Avoid panics on out-of-range route and rebalance timestamps. Compute `total_spent_sats` with checked arithmetic.
- `sling-stats` files: Log a warning and skip an overflowing or unreadable file during multi-channel summaries. Return the error on single-channel queries. Log invalid lines instead of dropping them or deleting corrupt files.
- Pathfinding: Stop applying the 50% remote-liquidity rule to our own candidate channels. Rebalances can now exceed 50% of `htlc_maximum_msat` when local or remote balance allows it.
- Pathfinding: Keep the `ChanNotInGraph` state instead of overwriting it with `NoRoute`. Check reused routes against new exclusions and temporary bans. Remove stale `parallel_ban` entries.
- Channel checks: Use checked arithmetic for channel amounts and fees instead of unchecked unwraps and saturating math. Log a warning and skip invalid candidate channels.
- `waitsendpay`: Remove pending `pays` entries if `ClnRpc::new` fails. Check returned payment amounts and fees with checked arithmetic.
- `waitsendpay` failures: Limit intermediate edges on `0x0x0` node failures so `sling` does not retry the same route. On 2-hop routes, ban the first hop temporarily.
- `refresh_graph`: Reset the in-memory graph when the task restarts or falls back to offset `0` after compaction. This clears stale closed channels.
- `askrene`: Retry quietly when `askrene-listlayers` returns an empty list instead of logging repeated errors.
- `clear_stats`: Do not rewrite unchanged stats files so active jobs do not race with cleanup. Delete stats files that become empty.
- `excepts.json` and `excepts_peers.json`: Return a parse error on corrupt non-empty files instead of clearing saved exceptions. Write both files atomically.
- `htlc_accepted`: Use `hook.peer_id` on CLN v25.12+ to identify the peer for a mismatched HTLC instead of scanning `peer_channels`.
- `block_added`: Return an error instead of panicking on a non-integer block height.
- Options: Show the unit-scaled upper limit in `validate_u64_input` errors for minute and day options.

## [4.3.3] - 2026-11-25

### Changed
- cap per-hop CLTV delta at `500` blocks and total route CLTV delta at `1008` blocks during pathfinding to prevent excessive HTLC lockups and `sendpay` rejections
- `sling-job` / `sling-once`: validate `target` is within `0.0..=1.0` and cap `maxhops` at `20` (matching the BOLT 4 limit)
- `sling-candidates-min-age`: fixed option description from `days` to `blocks`

### Fixed
- **Security**: validate incoming rebalance HTLCs in `htlc_accepted` against CLN's `cltv-final`, the onion's `outgoing_cltv_value`, a per-rebalance `payment_secret`, and final-hop onion fields before releasing the preimage
- fixed a race on fast routes where an incoming rebalance HTLC could arrive before `sendpay` returned, causing the job to stop with `WIRE_INCORRECT_OR_UNKNOWN_PAYMENT_DETAILS`
- `sling-once`: fixed race allowing duplicate concurrent runs on rapid calls, infinite retry loops on fatal errors, premature removal from channel exclusions when `paralleljobs > 1`, and over-rebalancing when a payment times out after its preimage was already released
- fixed inbound-fee pathfinding so negative inbound fees can no longer mask expensive upstream channels, and fixed first-hop inbound-fee lookup for `push` jobs
- fixed `WAITSENDPAY_TIMEOUT` liquidity updates mistakenly constraining our own first outgoing channel instead of intermediate hops
- fixed rebalance jobs stopping on `askrene-inform-channel` errors (e.g. when the `xpay` layer does not exist yet) or when `waitsendpay` omits optional error fields (e.g. unparseable onion failures), and only inform askrene on `WIRE_TEMPORARY_CHANNEL_FAILURE`
- fixed private channel SCID alias handling for incoming HTLC resolution (`alias.local`) and temporary channel bans
- fixed candidate selection ignoring `spendable_msat` / `receivable_msat` (channel reserves and pending HTLCs)
- fixed `sling-except-chan remove` being able to remove active job channels from exclusions
- prevented `jobs.json` from being wiped on parse errors or transient `listpeerchannels` failures, and write `jobs.json` atomically
- fixed gossip reader hangs on partial records at EOF and cleared stale closed channels after missed gossip store compactions
- fixed `sling-reset-liquidity-interval` changes via `setconfig` not taking effect in the askrene liquidity task
- fixed potential overflows/underflows in `sling-stats` weighted fee averages, `sling-candidates-min-age` logging, and `push` jobs with `sling-max-htlc-count > 65535`

## [4.3.2] - 2026-09-15

### Changed
- reverted log level of task errors to `warn` again to fix CI flake

### Fixed
- `sling-depleteuptoamount`: the default value was effectively 1000x too large. The default is now `2000000` sats as documented

## [4.3.1] - 2026-08-10

### Fixed
- use the `help` rpc instead of the (custom) version string to determine available rpc methods
- validate amount in htlc hook handler
- don't shutdown plugin if a background task fails, increase log level instead and restart task
- fixed `sling-deletejob` with `delete_stats=true` not deleting stat files
- fixed typo in `sling-go` output json: `tasks_failed_start:` -> `tasks_failed_start`
- a few theoretical integer overflows

## [4.3.0] - 2026-06-07

### Added
- read blip 18 inbound fees from the gossip file and make use of them as much as possible

### Changed
- updated `cln-rpc` and `cln-plugin` to v0.7

## [4.2.1] - 2026-03-29

### Changed
- updated `cln-rpc`, `cln-plugin` and `bitcoin` dependencies

## [4.2.0] - 2026-02-16

### Fixed
- gossip store reader can handle gossip store compaction for CLN v26.04+

## [4.1.3] - 2025-12-30

### Fixed
- `sling-once`: if a channel was closed during this command, `sling` would not exit the job properly and also cause `sling-stats` to hang

## [4.1.2] - 2025-11-28

### Fixed
- Don't exit if xpay layer was not created yet (should only happen in CI)

## [4.1.1] - 2025-09-10

### Fixed
- Important fix if you have more than one channel with the same peer (see [Issue#11](https://github.com/daywalker90/sling/issues/11)): They can choose on which channel to forward sats to you and might not choose the scid from ``sling``'s route. This can be counter-productive and lead to pointless back and forth on the same channel while losing sats to fees. ``sling`` now checks if the sats arrive on the correct channel and if not fails the rebalance and bans the peer for one hour at which point it will try again. Reported by @whitslack, thank you!

## [4.1.0] - 2025-08-26

### Added
- ``sling-deletejob``: add an optional boolean argument `delete_stats` which defaults to ``false``. If set to ``true`` it will delete the stats of the job(s) aswell.
- ``sling-autogo``: new option that defaults to ``false``. If set to ``true`` it will automatically start all rebalance jobs upon sling startup.

### Changed
- raised MSRV to 1.85 since both CLN and debian stable now support it


## [4.0.0] - 2025-07-28

### Removed
- Dropped support for `CLN <= v24.02`, upgrade your node!
- :warning: Make sure to comment out any removed options in your config
- ``sling-refresh-peers-interval``: Lowering it from the default 1 doesn't help much and if you must set it higher your node is probably too slow anyways
- ``sling-refresh-gossmap-interval``: Gossip reader is so fast now there is no good reason to keep it

### Added
- `sling-once`: New command to rebalance a specific amount once
- `sling-stats`: Added human readable table view for when you provide a ShortChannelId, json flag can still be set
- Sling now also periodically reads constraint information from the ``xpay`` layer in ``CLN >= v24.11``

### Changed
- Optimized gossip file reader to be ~20x faster with similar memory usage. On my system it can read a fully synced gossip file in ~110ms and periodical checks for updates are now instant: ~0ms.
- Optimized route search to be ~2x faster, on my system down from ~25ms to ~13ms.
- Make use of the new trace level logging, some debug logs are now trace
- If possible show node alias in failure log message instead of id
- ``sling-reset-liquidity-interval``: Default value increased to 360m again, if liquidity beliefs are forgotten too quickly it may result in an infinite loop of trying the very cheapest, never succeeding paths
- Slightly increased the minimum channel cost in pathfinding
- Use actual default options so they show up in CLN's ``listconfigs``
- Refactor to show method usage in CLN's ``help``
- switch from jemalloc to mimalloc for compatibility on systems using page sizes >4k

### Fixed
- You can no longer add your own channels or your own node id to exceptions, for candidate control use ``candidatelist``/``outppm``
- Jobstates are now sorted properly in the stats view

## [3.0.6] - 2025-05-03

### Fixed
- no longer require scid aliases for private channels during route calculation aswell

## [3.0.5] - 2025-05-01

### Changed
- no longer require scid aliases for private channels

## [3.0.4] - 2025-04-29

### Added

- more debug logging for candidates selection

### Changed

- only add private channels to graph if they have an alias, remove private channels without an alias
- lower log level to debug for repetitive graph refresh lines

## [3.0.3] - 2025-03-11

### Changed

- check private channels for existing aliases when adding a job

## [3.0.2] - 2025-02-24

### Fixed

- support modified cln clients with prefix in version strings

## [3.0.1] - 2025-02-23

### Fixed

- no longer panic when private channels have missing aliases or bogus entries (still not possible to rebalance these channels without the correct data from cln)

## [3.0.0] - 2024-12-10

### Added

- ``sling-inform-layers``: CLN 24.11+ will inform these layers about sling's liquidity information gained by failed rebalances. Can be stated multiple times. Defaults to ``xpay`` which will help the ``xpay`` command.

### Changed

- ``sling-reset-liquidity-interval`` defaults to 60m now and checks every 2m (previously: 360m/10m). This is to be in sync with the aging of ``xpay``'s layer

### Fixed

- ``sling-refresh-peers-interval`` was not actually dynamic
- ``sling-refresh-aliasmap-interval`` was not actually dynamic
- ``sling-refresh-gossmap-interval`` was not actually dynamic
- ``sling-reset-liquidity-interval`` was not actually dynamic

### Removed

- ``sling-utf8``, it was not used

## [2.1.1] - 2024-10-21

### Fixed
- rebalances between private channels would fail after the first if only private channels are candidates

## [2.1.0] - 2024-09-23

### Added
- nix flake (thanks to @RCasatta)
- optional boolean argument for ``sling-stats`` to set output of the summary to json, e.g. ``sling-stats true``

### Changed
- updated dependencies

## [2.0.0] - 2024-06-05

### Added

- ``sling-refresh-gossmap-interval``: How often to read ``gossip_store`` updates in seconds. Default is every ``10``s

### Changed

- ``sling`` now reads the ``gossip_store`` file directly instead of polling the whole graph via ``listchannels``. This drastically reduces CPU usage on and especially after the first read. Also, since ``sling`` is reading incremental changes to the ``gossip_store`` file, it can poll it much more often to keep a closer track of any gossip changes.
- Options code refactored. All options are now natively dynamic and there is no longer any manual reading of config files. Read the updated README section on how to set options for more information

### Removed

- ``sling-refresh-graph-interval``, replaced by ``sling-refresh-gossmap-interval``

### Fixed

- Restored backward compatibility to v23.11
- When running ``paralleljobs``>1 there were still duplicate routes taken sometimes

## [1.6.0] - 2024-05-03

### Changed

- if you had the plugin with config file options start with CLN and then changed an option and only reloaded the plugin, CLN would pass stale option values to the plugin so the load priority changed to:
    1. config file options
    2. ``plugin start`` options

### Fixed

- possibly fixed another rare deadlock
