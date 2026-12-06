use std::{
    fmt::{self, Display},
    str::FromStr,
};

use anyhow::{Error, anyhow};
use cln_rpc::{
    model::responses::ListpeerchannelsChannels,
    primitives::{Amount, PublicKey, ShortChannelId},
};
use serde::{Deserialize, Serialize};
use tabled::Tabled;

#[derive(Debug, Clone, Serialize, Deserialize, Copy, PartialEq, Eq)]
pub enum SatDirection {
    #[serde(alias = "pull")]
    Pull,
    #[serde(alias = "push")]
    Push,
}

impl FromStr for SatDirection {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "pull" => Ok(SatDirection::Pull),
            "push" => Ok(SatDirection::Push),
            _ => Err(anyhow!("could not parse flow direction from `{s}`")),
        }
    }
}
impl fmt::Display for SatDirection {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match *self {
            SatDirection::Pull => write!(f, "pull"),
            SatDirection::Push => write!(f, "push"),
        }
    }
}

#[derive(Debug, Deserialize, Serialize, Clone, PartialEq)]
pub struct Job {
    pub sat_direction: SatDirection,
    #[serde(alias = "amount")]
    pub amount_msat: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outppm: Option<u64>,
    pub maxppm: u32,
    #[serde(alias = "candidatelist")]
    #[serde(skip_serializing_if = "Option::is_none")]
    candidates: Option<Vec<ShortChannelId>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    target: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    maxhops: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    depleteuptopercent: Option<f64>,
    #[serde(alias = "depleteuptoamount")]
    #[serde(skip_serializing_if = "Option::is_none")]
    depleteuptoamount_msat: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    paralleljobs: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub onceamount_msat: Option<u64>,
}

impl Display for Job {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let mut parts: Vec<String> = Vec::new();
        parts.push(format!("sat_direction:{}", self.sat_direction));
        parts.push(format!("amount_msat:{}", self.amount_msat));
        parts.push(format!("maxppm:{}", self.maxppm));

        if let Some(o) = self.outppm {
            parts.push(format!("outppm:{o}"));
        }
        if let Some(c) = &self.candidates {
            parts.push(format!(
                "candidates:{}",
                c.iter()
                    .map(std::string::ToString::to_string)
                    .collect::<Vec<String>>()
                    .join(",")
            ));
        }
        if let Some(t) = self.target {
            parts.push(format!("target:{t}"));
        }
        if let Some(m) = self.maxhops {
            parts.push(format!("maxhops:{m}"));
        }
        if let Some(d) = self.depleteuptopercent {
            parts.push(format!("depleteuptopercent:{d}"));
        }
        if let Some(d) = self.depleteuptoamount_msat {
            parts.push(format!("depleteuptoamount_msat:{d}"));
        }
        if let Some(p) = self.paralleljobs {
            parts.push(format!("paralleljobs:{p}"));
        }
        if let Some(t) = self.onceamount_msat {
            parts.push(format!("onceamount_msat:{t}"));
        }

        write!(f, "{}", parts.join(" "))
    }
}

impl Job {
    pub fn new(
        sat_direction: SatDirection,
        amount_msat: u64,
        outppm: Option<u64>,
        maxppm: u32,
    ) -> Job {
        Job {
            sat_direction,
            amount_msat,
            outppm,
            maxppm,
            candidates: None,
            target: None,
            maxhops: None,
            depleteuptopercent: None,
            depleteuptoamount_msat: None,
            paralleljobs: None,
            onceamount_msat: None,
        }
    }
    pub fn add_candidates(&mut self, candidates: Vec<ShortChannelId>) {
        self.candidates = Some(candidates);
    }
    pub fn add_target(&mut self, target: f64) {
        self.target = Some(target);
    }
    pub fn add_maxhops(&mut self, maxhops: u8) {
        self.maxhops = Some(maxhops);
    }
    pub fn add_depleteuptopercent(&mut self, depleteuptopercent: f64) {
        self.depleteuptopercent = Some(depleteuptopercent);
    }
    pub fn add_depleteuptoamount_msat(&mut self, depleteuptoamount_msat: u64) {
        self.depleteuptoamount_msat = Some(depleteuptoamount_msat);
    }
    pub fn add_paralleljobs(&mut self, paralleljobs: u16) {
        self.paralleljobs = Some(paralleljobs);
    }
    pub fn add_onceamount_msat(&mut self, amount_msat: u64) {
        self.onceamount_msat = Some(amount_msat);
    }
    pub fn is_balanced(
        &self,
        channel: &ListpeerchannelsChannels,
        chan_id: &ShortChannelId,
    ) -> Result<bool, Error> {
        let target_cap = self.target_cap(channel)?;
        if self.onceamount_msat.is_none() {
            log::debug!("{}: target: {}sats", chan_id, target_cap / 1_000);
        }

        let channel_msat = Amount::msat(
            &channel
                .total_msat
                .ok_or_else(|| anyhow!("{chan_id}: channel is missing total_msat"))?,
        );
        let to_us_msat = Amount::msat(
            &channel
                .to_us_msat
                .ok_or_else(|| anyhow!("{chan_id}: channel is missing to_us_msat"))?,
        );

        match self.sat_direction {
            SatDirection::Pull => Ok(to_us_msat >= target_cap),
            SatDirection::Push => {
                let to_them_msat = channel_msat.checked_sub(to_us_msat).ok_or_else(|| {
                    anyhow!(
                        "{chan_id}: channel to_us_msat ({to_us_msat}) exceeds total_msat ({channel_msat})"
                    )
                })?;
                Ok(to_them_msat >= target_cap)
            }
        }
    }
    pub fn target_cap(&self, channel: &ListpeerchannelsChannels) -> Result<u64, Error> {
        let target = self.get_target();

        let total_msat = Amount::msat(
            &channel
                .total_msat
                .ok_or_else(|| anyhow!("channel is missing total_msat"))?,
        );
        if self.onceamount_msat.is_some() {
            return Ok(total_msat);
        }
        let reserve_msat = match self.sat_direction {
            SatDirection::Pull => Amount::msat(
                &channel
                    .their_reserve_msat
                    .ok_or_else(|| anyhow!("channel is missing their_reserve_msat"))?,
            ),
            SatDirection::Push => Amount::msat(
                &channel
                    .our_reserve_msat
                    .ok_or_else(|| anyhow!("channel is missing our_reserve_msat"))?,
            ),
        };

        let mut target_cap = (total_msat as f64 * target) as u64;
        let max_cap = total_msat
            .checked_sub(reserve_msat)
            .and_then(|v| v.checked_sub(1_000))
            .ok_or_else(|| {
                anyhow!("channel total_msat ({total_msat}) too small for reserve ({reserve_msat})")
            })?;
        if target_cap >= max_cap {
            target_cap = max_cap.checked_sub(1_000).ok_or_else(|| {
                anyhow!("channel total_msat ({total_msat}) too small for reserve ({reserve_msat})")
            })?;
        }
        Ok(target_cap)
    }
    pub fn get_maxhops(&self, config_maxhops: u8) -> u8 {
        if let Some(mh) = self.maxhops {
            mh.saturating_add(1)
        } else {
            config_maxhops.saturating_add(1)
        }
    }
    pub fn get_target(&self) -> f64 {
        self.target.unwrap_or(0.5)
    }
    pub fn get_depleteuptoamount_msat(&self, config_depleteuptoamount_msat: u64) -> u64 {
        if let Some(da) = self.depleteuptoamount_msat {
            da
        } else {
            config_depleteuptoamount_msat
        }
    }
    pub fn get_depleteuptopercent(&self, config_depleteuptopercent: f64) -> f64 {
        if let Some(dp) = self.depleteuptopercent {
            dp
        } else {
            config_depleteuptopercent
        }
    }
    pub fn get_paralleljobs(&self, config_paralleljobs: u16) -> u16 {
        if let Some(pj) = self.paralleljobs {
            pj
        } else {
            config_paralleljobs
        }
    }
    pub fn get_candidates(&self) -> Vec<ShortChannelId> {
        if let Some(c) = &self.candidates {
            c.clone()
        } else {
            Vec::new()
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ChannelPartnerStats {
    pub scid: ShortChannelId,
    pub alias: String,
    pub sats: u64,
}

impl Display for ChannelPartnerStats {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:25} {:18} {:10}sats",
            self.alias.replace(|c: char| !c.is_ascii(), "?"),
            self.scid.to_string(),
            self.sats
        )
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PeerPartnerStats {
    pub peer_id: PublicKey,
    pub alias: String,
    pub count: u32,
}
impl Display for PeerPartnerStats {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:25} {} fails: {:5}",
            self.alias.replace(|c: char| !c.is_ascii(), "?"),
            self.peer_id,
            self.count
        )
    }
}

#[derive(Debug, Deserialize, Serialize, Clone, PartialEq)]
pub struct FailureReasonCount {
    pub failure_reason: String,
    pub failure_count: u32,
}
impl Display for FailureReasonCount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.failure_reason, self.failure_count)
    }
}

#[derive(Debug, Deserialize, Serialize, Clone, PartialEq, Tabled)]
pub struct FailuresInTimeWindow {
    pub time_window_days: String,
    pub total_amount_tried_sats: u64,
    #[tabled(display("Self::display_fail_reasons"))]
    pub top_5_failure_reasons: Vec<FailureReasonCount>,
    #[tabled(display("Self::display_fail_nodes"))]
    pub top_5_fail_nodes: Vec<PeerPartnerStats>,
    #[tabled(display("Self::display_chan_partners"))]
    pub top_5_channel_partners: Vec<ChannelPartnerStats>,
    #[tabled(display("tabled::derive::display::option", "N/A"))]
    pub most_common_hop_count: Option<u8>,
    pub time_of_last_attempt: String,
    pub total_rebalances_tried: u64,
}
impl FailuresInTimeWindow {
    pub fn display_fail_reasons(top_5_failure_reasons: &[FailureReasonCount]) -> String {
        top_5_failure_reasons
            .iter()
            .map(std::string::ToString::to_string)
            .collect::<Vec<String>>()
            .join("\n")
    }
    pub fn display_fail_nodes(top_5_fail_nodes: &[PeerPartnerStats]) -> String {
        top_5_fail_nodes
            .iter()
            .map(std::string::ToString::to_string)
            .collect::<Vec<String>>()
            .join("\n")
    }
    pub fn display_chan_partners(top_5_channel_partners: &[ChannelPartnerStats]) -> String {
        top_5_channel_partners
            .iter()
            .map(std::string::ToString::to_string)
            .collect::<Vec<String>>()
            .join("\n")
    }
}

#[derive(Debug, Deserialize, Serialize, Clone, PartialEq, Tabled)]
pub struct SuccessesInTimeWindow {
    pub time_window_days: String,
    pub total_amount_sats: u64,
    pub feeppm_weighted_avg: u64,
    pub feeppm_min: u32,
    pub feeppm_max: u32,
    pub feeppm_median: u32,
    pub feeppm_90th_percentile: u32,
    #[tabled(display("Self::display_partners"))]
    pub top_5_channel_partners: Vec<ChannelPartnerStats>,
    #[tabled(display("tabled::derive::display::option", "N/A"))]
    pub most_common_hop_count: Option<u8>,
    pub time_of_last_rebalance: String,
    #[tabled(display("tabled::derive::display::option", "N/A"))]
    pub last_channel_partner: Option<ShortChannelId>,
    pub total_rebalances: u64,
    pub total_spent_sats: u64,
}
impl SuccessesInTimeWindow {
    pub fn display_partners(top_5_channel_partners: &[ChannelPartnerStats]) -> String {
        top_5_channel_partners
            .iter()
            .map(std::string::ToString::to_string)
            .collect::<Vec<String>>()
            .join("\n")
    }
}

#[derive(Debug, Deserialize, Serialize, Clone, PartialEq)]
pub struct SlingStats {
    pub successes_in_time_window: Option<SuccessesInTimeWindow>,
    pub failures_in_time_window: Option<FailuresInTimeWindow>,
}
