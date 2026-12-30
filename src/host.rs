//! Screen-lock and power state of the machine running Claude Code, and the
//! work tier derived from it.
//!
//! Only macOS can be read; elsewhere [`read`] returns `None`. Everything
//! outside the `macos` module is plain data and pure functions.

use serde::Serialize;

use crate::session::SessionReport;
use crate::usage::UsageReport;

#[cfg(target_os = "macos")]
mod macos;

/// Battery current. Negative while the battery discharges.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Milliamps(pub i32);

/// Battery terminal voltage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Millivolts(pub u32);

/// State of charge, 0 to 100.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub struct Percent(pub u8);

/// A charger's rated output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Watts(pub u32);

/// Time since the last keyboard or pointer input.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(transparent)]
pub struct Seconds(pub f64);

/// Where the machine draws power from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Ac,
    Battery,
}

/// Whether someone is at the machine.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Presence {
    pub locked: bool,
    pub idle: Seconds,
}

/// Battery and charger readings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Power {
    pub source: Source,
    pub percent: Percent,
    pub charging: bool,
    /// The battery controller is holding the charge back on purpose, as
    /// Optimized Battery Charging or a charge limit does, and may run the
    /// machine from the battery meanwhile.
    pub charge_held: bool,
    pub current: Milliamps,
    pub voltage: Millivolts,
    pub adapter: Option<Watts>,
}

/// How hard Claude should work, given the power situation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    Full,
    Conserve,
    Minimal,
}

/// Averaged current below this counts as draining, so a burst on a charger
/// that otherwise keeps up does not flip the tier.
const DRAIN_THRESHOLD: Milliamps = Milliamps(-100);
/// On battery, conserve at or below this charge.
const CONSERVE_AT_OR_BELOW: Percent = Percent(50);
/// Below this charge, heavy work stops whatever the source.
const MINIMAL_BELOW: Percent = Percent(20);
/// A charger this strong covers a full-speed build: the machine drew about
/// 40 W with every core loaded.
const STRONG_CHARGER: Watts = Watts(60);
/// A held charge counts as deliberate only above this. A battery still
/// draining below it on a strong charger is not being held for its health.
const HOLD_TRUSTED_ABOVE: Percent = Percent(50);

impl Power {
    /// Power into (positive) or out of (negative) the battery.
    #[must_use]
    pub fn battery_watts(&self) -> f64 {
        f64::from(self.current.0) * f64::from(self.voltage.0) / 1_000_000.0
    }

    fn draining(&self) -> bool {
        self.current.0 < DRAIN_THRESHOLD.0
    }

    /// Draining on AC only because the charge is on hold, with a charger that
    /// takes the load back once the battery reaches its hold level.
    fn draining_to_hold(&self) -> bool {
        let strong = self.adapter.is_some_and(|w| w.0 >= STRONG_CHARGER.0);
        self.charge_held && strong && self.percent > HOLD_TRUSTED_ABOVE
    }
}

/// One reading of the machine. Either half is `None` when it cannot be read:
/// no GUI session for presence, no battery for power.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Snapshot {
    pub presence: Option<Presence>,
    pub power: Option<Power>,
}

impl Snapshot {
    #[must_use]
    pub fn tier(&self) -> Tier {
        let Some(power) = self.power else {
            return Tier::Full;
        };
        // On AC the battery matters only when the charger is losing; on
        // battery it always drains, so the charge left decides.
        let draining = match power.source {
            Source::Ac => power.draining() && !power.draining_to_hold(),
            Source::Battery => true,
        };
        let comfortable = match power.source {
            Source::Ac => false,
            Source::Battery => power.percent > CONSERVE_AT_OR_BELOW,
        };
        if !draining || comfortable {
            Tier::Full
        } else if power.percent < MINIMAL_BELOW {
            Tier::Minimal
        } else {
            Tier::Conserve
        }
    }

    #[must_use]
    pub fn reason(&self) -> String {
        let Some(power) = self.power else {
            return "no battery reading".to_string();
        };
        // Clamped so a battery that briefly reads zero or charging just after
        // unplugging does not report "-0.0 W" drawn.
        let outflow = (-power.battery_watts()).max(0.0);
        match (power.source, power.adapter) {
            (Source::Ac, _) if !power.draining() => "on AC, battery holding".to_string(),
            (Source::Ac, Some(Watts(w))) if power.draining_to_hold() => {
                format!("on AC ({w} W), charge on hold, battery draining {outflow:.1} W")
            }
            (Source::Ac, Some(Watts(w))) => {
                format!("on AC ({w} W) but battery draining {outflow:.1} W")
            }
            (Source::Ac, None) => format!("on AC but battery draining {outflow:.1} W"),
            (Source::Battery, _) => {
                format!("on battery at {}%, drawing {outflow:.1} W", power.percent.0)
            }
        }
    }
}

/// The JSON printed by `claude-statusline state`. Hooks parse it, so its field
/// names are a contract: every field lives in a report struct here rather than
/// being serialized from the domain types, and tests pin the shape.
#[derive(Debug, Serialize)]
pub struct Report {
    pub supported: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub presence: Option<PresenceReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub power: Option<PowerReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tier: Option<Tier>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub usage: UsageReport,
    pub session: SessionReport,
}

/// The `presence` object in [`Report`].
#[derive(Debug, Serialize)]
pub struct PresenceReport {
    pub locked: bool,
    pub idle_seconds: Seconds,
}

/// The `power` object in [`Report`], with units in the field names.
/// `adapter_watts` is `null` on battery.
#[derive(Debug, Serialize)]
pub struct PowerReport {
    pub source: Source,
    pub battery_percent: Percent,
    pub charging: bool,
    pub charge_held: bool,
    pub battery_current_ma: Milliamps,
    pub battery_voltage_mv: Millivolts,
    pub battery_watts: f64,
    pub adapter_watts: Option<Watts>,
}

impl Report {
    #[must_use]
    pub fn new(snapshot: Option<Snapshot>, usage: UsageReport, session: SessionReport) -> Self {
        let Some(snapshot) = snapshot else {
            return Self {
                supported: false,
                presence: None,
                power: None,
                tier: None,
                reason: None,
                usage,
                session,
            };
        };
        Self {
            supported: true,
            presence: snapshot.presence.map(|p| PresenceReport {
                locked: p.locked,
                idle_seconds: p.idle,
            }),
            power: snapshot.power.map(|p| PowerReport {
                source: p.source,
                battery_percent: p.percent,
                charging: p.charging,
                charge_held: p.charge_held,
                battery_current_ma: p.current,
                battery_voltage_mv: p.voltage,
                battery_watts: (p.battery_watts() * 100.0).round() / 100.0,
                adapter_watts: p.adapter,
            }),
            tier: Some(snapshot.tier()),
            reason: Some(snapshot.reason()),
            usage,
            session,
        }
    }
}

/// Read the machine's state, or `None` where reading is unsupported.
#[must_use]
pub fn read() -> Option<Snapshot> {
    #[cfg(target_os = "macos")]
    {
        Some(Snapshot {
            presence: macos::presence(),
            power: macos::power(),
        })
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// Like [`read`] without presence, which costs several milliseconds and which
/// the statusline does not render.
#[must_use]
pub fn read_power() -> Option<Snapshot> {
    #[cfg(target_os = "macos")]
    {
        Some(Snapshot {
            presence: None,
            power: macos::power(),
        })
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::Loaded;

    fn ac(current: i32, percent: u8) -> Snapshot {
        Snapshot {
            presence: None,
            power: Some(Power {
                source: Source::Ac,
                percent: Percent(percent),
                charging: false,
                charge_held: false,
                current: Milliamps(current),
                voltage: Millivolts(12_700),
                adapter: Some(Watts(30)),
            }),
        }
    }

    fn battery(percent: u8) -> Snapshot {
        Snapshot {
            presence: None,
            power: Some(Power {
                source: Source::Battery,
                percent: Percent(percent),
                charging: false,
                charge_held: false,
                current: Milliamps(-770),
                voltage: Millivolts(12_700),
                adapter: None,
            }),
        }
    }

    #[test]
    fn no_battery_is_full() {
        assert_eq!(Snapshot::default().tier(), Tier::Full);
        assert_eq!(Snapshot::default().reason(), "no battery reading");
    }

    #[test]
    fn ac_holding_charge_is_full() {
        assert_eq!(ac(0, 30).tier(), Tier::Full);
        assert_eq!(ac(1_500, 30).tier(), Tier::Full);
    }

    #[test]
    fn ac_draw_inside_threshold_is_full() {
        assert_eq!(ac(-99, 80).tier(), Tier::Full);
        assert_eq!(ac(-100, 80).tier(), Tier::Full);
    }

    #[test]
    fn ac_draining_is_conserve() {
        assert_eq!(ac(-101, 80).tier(), Tier::Conserve);
        assert_eq!(ac(-480, 20).tier(), Tier::Conserve);
    }

    #[test]
    fn ac_draining_below_twenty_is_minimal() {
        assert_eq!(ac(-480, 19).tier(), Tier::Minimal);
    }

    fn held(adapter: u32, percent: u8) -> Snapshot {
        let mut snapshot = ac(-528, percent);
        if let Some(power) = snapshot.power.as_mut() {
            power.charge_held = true;
            power.adapter = Some(Watts(adapter));
        }
        snapshot
    }

    #[test]
    fn draining_to_a_charge_hold_on_a_strong_charger_is_full() {
        assert_eq!(held(140, 83).tier(), Tier::Full);
        assert_eq!(held(60, 51).tier(), Tier::Full);
        assert_eq!(
            held(140, 83).reason(),
            "on AC (140 W), charge on hold, battery draining 6.7 W"
        );
    }

    #[test]
    fn charge_hold_on_a_weak_charger_still_conserves() {
        assert_eq!(held(59, 83).tier(), Tier::Conserve);
        assert_eq!(
            held(59, 83).reason(),
            "on AC (59 W) but battery draining 6.7 W"
        );
    }

    #[test]
    fn charge_hold_is_not_trusted_at_or_below_half() {
        assert_eq!(held(140, 50).tier(), Tier::Conserve);
        assert_eq!(held(140, 19).tier(), Tier::Minimal);
    }

    #[test]
    fn charge_hold_without_a_known_adapter_still_conserves() {
        let mut snapshot = held(140, 83);
        if let Some(power) = snapshot.power.as_mut() {
            power.adapter = None;
        }
        assert_eq!(snapshot.tier(), Tier::Conserve);
    }

    #[test]
    fn strong_charger_draining_without_a_hold_conserves() {
        let mut snapshot = held(140, 83);
        if let Some(power) = snapshot.power.as_mut() {
            power.charge_held = false;
        }
        assert_eq!(snapshot.tier(), Tier::Conserve);
    }

    #[test]
    fn battery_bands() {
        assert_eq!(battery(51).tier(), Tier::Full);
        assert_eq!(battery(50).tier(), Tier::Conserve);
        assert_eq!(battery(20).tier(), Tier::Conserve);
        assert_eq!(battery(19).tier(), Tier::Minimal);
    }

    #[test]
    #[expect(clippy::unwrap_used, reason = "the fixture always has power")]
    fn battery_watts_is_signed() {
        let power = ac(-480, 78).power.unwrap();
        assert!((power.battery_watts() - -6.096).abs() < 1e-9);
    }

    #[test]
    #[expect(clippy::unwrap_used, reason = "the fixture always has power")]
    fn battery_reason_never_shows_negative_draw() {
        let mut snapshot = battery(100);
        snapshot.power.as_mut().unwrap().current = Milliamps(0);
        assert_eq!(snapshot.reason(), "on battery at 100%, drawing 0.0 W");
        snapshot.power.as_mut().unwrap().current = Milliamps(95);
        assert_eq!(snapshot.reason(), "on battery at 100%, drawing 0.0 W");
    }

    fn no_usage() -> UsageReport {
        UsageReport::new(&Loaded::Missing, 0)
    }

    fn no_session() -> SessionReport {
        SessionReport::unavailable(None, "no session".to_string())
    }

    fn with_presence(mut snapshot: Snapshot) -> Snapshot {
        snapshot.presence = Some(Presence {
            locked: true,
            idle: Seconds(2820.5),
        });
        snapshot
    }

    /// Pins the JSON that `claude-guard` and other hooks parse with jq.
    #[test]
    fn report_json_contract_on_ac() {
        insta::assert_json_snapshot!(Report::new(
            Some(with_presence(ac(-480, 78))),
            no_usage(),
            no_session()
        ));
    }

    #[test]
    fn report_json_contract_on_battery() {
        insta::assert_json_snapshot!(Report::new(
            Some(with_presence(battery(42))),
            no_usage(),
            no_session()
        ));
    }

    #[test]
    fn reasons_name_the_cause() {
        assert_eq!(ac(0, 80).reason(), "on AC, battery holding");
        assert_eq!(
            ac(-480, 78).reason(),
            "on AC (30 W) but battery draining 6.1 W"
        );
        assert_eq!(battery(78).reason(), "on battery at 78%, drawing 9.8 W");
    }

    #[test]
    #[expect(clippy::unwrap_used, reason = "serializing a plain struct cannot fail")]
    fn unsupported_report_has_only_usage_and_session() {
        let json = serde_json::to_value(Report::new(None, no_usage(), no_session())).unwrap();
        let keys: Vec<_> = json.as_object().unwrap().keys().cloned().collect();
        assert_eq!(keys, ["session", "supported", "usage"]);
        assert_eq!(json["supported"], false);
    }

    #[test]
    #[expect(clippy::unwrap_used, reason = "serializing a plain struct cannot fail")]
    fn supported_report_carries_tier_and_rounded_watts() {
        let json = serde_json::to_value(Report::new(Some(ac(-480, 78)), no_usage(), no_session()))
            .unwrap();
        assert_eq!(json["supported"], true);
        assert_eq!(json["tier"], "conserve");
        assert_eq!(json["reason"], "on AC (30 W) but battery draining 6.1 W");
        assert_eq!(json["power"]["source"], "ac");
        assert_eq!(json["power"]["battery_percent"], 78);
        assert_eq!(json["power"]["battery_current_ma"], -480);
        assert_eq!(json["power"]["battery_watts"], -6.1);
        assert_eq!(json["power"]["adapter_watts"], 30);
        assert_eq!(json["power"]["charge_held"], false);
        assert!(json.get("presence").is_none());
    }
}
