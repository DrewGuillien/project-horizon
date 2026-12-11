//! Authoritative simulation resources for Project Horizon.

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

/// Authoritative simulation clock supporting tactical pause and 1x/4x/16x time compression.
#[derive(Resource, Serialize, Deserialize, Debug, Clone)]
pub struct SimClock {
    pub paused: bool,
    pub speed_multiplier: u8,
    pub total_elapsed_seconds: f64,
}

impl Default for SimClock {
    fn default() -> Self {
        Self {
            paused: false,
            speed_multiplier: 1,
            total_elapsed_seconds: 0.0,
        }
    }
}

impl SimClock {
    /// Returns the effective simulation scale (`0.0` when paused).
    pub fn effective_scale(&self) -> f64 {
        if self.paused {
            0.0
        } else {
            f64::from(self.speed_multiplier)
        }
    }
}

/// Cross-system event carried by physical NPC courier traffic across Jump Gates.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum GalaxyEventPayload {
    PriceShock {
        station_id: String,
        commodity_id: String,
        multiplier: f32,
    },
    BountyUpdate {
        target_id: String,
        amount: i64,
    },
    FactionRepChange {
        faction_id: String,
        delta: i32,
    },
}

/// Delayed cross-system information packet.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct CourierPacket {
    pub origin_system: String,
    pub destination_system: String,
    pub payload: GalaxyEventPayload,
    pub arrival_timestamp: f64,
}
