//! Project Horizon — Persistent Spacefaring Ship & Crew Management RPG.

#[cfg_attr(not(test), deny(clippy::unwrap_used))]
pub mod components;
#[cfg_attr(not(test), deny(clippy::unwrap_used))]
pub mod resources;
#[cfg_attr(not(test), deny(clippy::unwrap_used))]
pub mod systems;
pub mod ui;

#[cfg(test)]
mod tests {
    use super::resources::SimClock;

    #[test]
    fn paused_clock_has_zero_effective_scale() {
        let clock = SimClock {
            paused: true,
            speed_multiplier: 16,
            total_elapsed_seconds: 42.0,
        };
        assert_eq!(clock.effective_scale(), 0.0);
    }

    #[test]
    fn sim_clock_ron_round_trip() {
        let clock = SimClock {
            paused: false,
            speed_multiplier: 4,
            total_elapsed_seconds: 125.5,
        };
        let encoded = ron::to_string(&clock).expect("serialize SimClock to RON");
        let decoded: SimClock = ron::from_str(&encoded).expect("deserialize SimClock from RON");
        assert_eq!(decoded.paused, clock.paused);
        assert_eq!(decoded.speed_multiplier, clock.speed_multiplier);
        assert_eq!(decoded.total_elapsed_seconds, clock.total_elapsed_seconds);
    }

    #[test]
    fn sim_clock_bincode_round_trip() {
        let clock = SimClock {
            paused: true,
            speed_multiplier: 16,
            total_elapsed_seconds: 999.25,
        };
        let bytes = bincode::serde::encode_to_vec(&clock, bincode::config::standard())
            .expect("serialize SimClock to bincode");
        let (decoded, _): (SimClock, usize) =
            bincode::serde::decode_from_slice(&bytes, bincode::config::standard())
                .expect("deserialize SimClock from bincode");
        assert_eq!(decoded.paused, clock.paused);
        assert_eq!(decoded.speed_multiplier, clock.speed_multiplier);
        assert_eq!(decoded.total_elapsed_seconds, clock.total_elapsed_seconds);
    }
}
