//! Scenario configuration model and validation.

use std::collections::HashSet;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;

use anyhow::{Result, bail};
use serde::Deserialize;
use uuid::Uuid;

use crate::entity::DisEntityType;

use sleet_types::uci::v2_5::{ClassificationEnum, OwnerProducerEnum};

/// Top-level configuration loaded from a TOML file.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SupercellConfig {
    /// Log format: either "text" or "json".
    #[serde(default = "default_log_format")]
    pub log_format: String,
    /// All simulated entities in the scenario.
    pub entities: EntitiesConfig,
    /// DIS network and exercise settings.
    pub dis: DisConfig,
    /// Simulation tick rate in Hz (e.g. 10.0 for 10 ticks/sec)
    pub tick_hz: f64,
    /// Seconds to let the FDM run in trimmed flight before engaging autopilots.
    /// Defaults to 5.0 seconds if omitted.  During this period no FCS commands
    /// are written, allowing JSBSim to stabilise on its initial trim state.
    #[serde(default = "default_settle_secs")]
    pub settle_secs: f64,
    /// Optional FlightGear bridge configuration.
    pub flightgear: Option<FlightGearConfig>,
    /// Optional OMS integration configuration.
    pub oms: Option<OmsConfig>,
    /// Admin HTTP server bind address (e.g. "127.0.0.1:21300").
    /// Required to expose `/health`, `/ready`, `/status`, and Prometheus `/metrics`.
    /// Its bind IP may be overridden by `SUPERCELL_ADMIN_ADDRESS`.
    pub admin_bind_addr: Option<String>,
    /// Waypoint arrival threshold radius in metres.
    ///
    /// Runtime treats waypoints as 3D spheres in MSL-relative space and
    /// advances when `sqrt(horizontal_m^2 + vertical_m^2) < waypoint_threshold_m`.
    /// Defaults to 500.0 metres.
    #[serde(default = "default_waypoint_threshold_m")]
    pub waypoint_threshold_m: f64,
    /// Geoid undulation in metres (N = HAE - MSL).
    /// Config altitudes are assumed MSL; this offset converts to HAE for DIS.
    /// Negative means the geoid is below the ellipsoid (typical in Colorado: ~-16.2m).
    /// Default: 0.0 (no correction — treats config altitudes as HAE).
    #[serde(default)]
    pub geoid_undulation_m: f64,
    /// Log level filter. Supports tracing EnvFilter syntax.
    /// Overridden by RUST_LOG environment variable.
    /// Default: "supercell=info".
    #[serde(default = "default_log_level")]
    pub log_level: String,
    /// OpenTelemetry OTLP endpoint for trace export (requires --features otlp).
    #[serde(default)]
    pub otlp_endpoint: Option<String>,
}

fn default_log_format() -> String {
    "text".to_string()
}

fn default_log_level() -> String {
    "supercell=info".to_string()
}

fn default_settle_secs() -> f64 {
    5.0
}

fn default_waypoint_threshold_m() -> f64 {
    500.0
}

fn default_fg_fdm_send_port() -> u16 {
    21202
}

fn default_fg_ctrls_recv_port() -> u16 {
    21201
}

impl SupercellConfig {
    /// Resolve `admin_bind_addr`, applying an optional `SUPERCELL_ADMIN_ADDRESS` IP override.
    pub fn resolve_admin_bind_addr(&self) -> Result<Option<String>> {
        self.resolve_admin_bind_addr_from(|k| std::env::var(k).ok())
    }

    /// Resolve `admin_bind_addr` using a caller-supplied environment lookup function.
    pub fn resolve_admin_bind_addr_from<F>(&self, get_env: F) -> Result<Option<String>>
    where
        F: Fn(&str) -> Option<String>,
    {
        let Some(ref raw_addr) = self.admin_bind_addr else {
            return Ok(None);
        };
        let Some(override_ip) = get_env("SUPERCELL_ADMIN_ADDRESS")
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
        else {
            return Ok(Some(raw_addr.clone()));
        };
        let ip: IpAddr = override_ip.parse().map_err(|_| {
            anyhow::anyhow!(
                "invalid SUPERCELL_ADMIN_ADDRESS='{override_ip}'; expected a valid IPv4 or IPv6 address"
            )
        })?;
        let mut socket_addr: SocketAddr = raw_addr.parse().map_err(|_| {
            anyhow::anyhow!(
                "invalid admin_bind_addr='{raw_addr}'; expected a valid socket address when overriding with SUPERCELL_ADMIN_ADDRESS"
            )
        })?;
        socket_addr.set_ip(ip);
        Ok(Some(socket_addr.to_string()))
    }

    /// Validate startup/runtime config contracts that are not fully captured by
    /// TOML type deserialization.
    pub fn validate_runtime_contracts(&self) -> Result<()> {
        validate_log_format(&self.log_format)?;
        validate_tick_hz(self.tick_hz)?;
        validate_waypoint_threshold_m(self.waypoint_threshold_m)?;
        if let Some(la_cal) = self.oms.as_ref().and_then(|oms| oms.la_cal.as_ref()) {
            la_cal.validate_runtime_contracts()?;
        }
        validate_unique_dis_entity_triplets(&self.entities)
    }

    /// Return the configured LA-CAL settings when present.
    pub fn la_cal_config(&self) -> Option<&LaCalConfig> {
        self.oms.as_ref().and_then(|oms| oms.la_cal.as_ref())
    }
}

/// OMS integration configuration.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OmsConfig {
    /// Optional LA-CAL WebSocket configuration.
    #[serde(rename = "la-cal")]
    pub la_cal: Option<LaCalConfig>,
}

/// LA-CAL WebSocket publishing configuration.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaCalConfig {
    /// WebSocket URL for the Sleet LA-CAL OWP endpoint.
    pub ws_url: String,
    /// Service ID to identify as to the LA-CAL router.
    pub service_id: String,
    /// UUID that identifies SuperCell's ownship as the UCI system.
    pub system_uuid: Option<Uuid>,
    /// UUID that identifies SuperCell's ownship as the UCI subsystem.
    pub subsystem_uuid: Option<Uuid>,
    /// Environment/Namespace UUID for UUIDv5 deterministic generation.
    /// Overridden by `SUPERCELL_NAMESPACE_UUID` or `NAMESPACE_UUID` when set and non-empty.
    pub namespace_uuid: Option<Uuid>,
    /// System name for UUIDv5 generation (default: "supercell").
    pub system_name: Option<String>,
    /// Subsystem name for UUIDv5 generation (default: "supercell.platform").
    pub subsystem_name: Option<String>,
    /// Optional mission name. Overridden by `SUPERCELL_MISSION_NAME` or `MISSION_NAME`
    /// when set and non-empty, otherwise falls back to `"mission"`.
    pub mission_name: Option<String>,
    /// Classification level for outbound UCI messages.
    #[serde(default = "default_classification")]
    pub classification: ClassificationEnum,
    /// Owner/Producer code for outbound UCI messages.
    #[serde(default = "default_owner_producer")]
    pub owner_producer: OwnerProducerEnum,
    /// PositionReport publication rate in Hz.
    pub position_hz: f64,
    /// PositionReportDetailed publication rate in Hz.
    pub prd_hz: f64,
}

fn default_classification() -> ClassificationEnum {
    ClassificationEnum::U
}

fn default_owner_producer() -> OwnerProducerEnum {
    OwnerProducerEnum::Usa
}

/// Default namespace UUID used for deterministic UUIDv5 generation.
pub const DEFAULT_NAMESPACE_UUID: Uuid = Uuid::from_u128(0x507e_1ce1_1111_4444_8888_507e_1ce1_1111);

fn first_non_empty_env<F>(get_env: &F, keys: &[&'static str]) -> Option<(&'static str, String)>
where
    F: Fn(&str) -> Option<String>,
{
    keys.iter().find_map(|&key| {
        get_env(key)
            .filter(|s| !s.trim().is_empty())
            .map(|s| (key, s.trim().to_string()))
    })
}

impl LaCalConfig {
    /// Validate runtime contracts for LA-CAL configuration values.
    pub fn validate_runtime_contracts(&self) -> Result<()> {
        validate_la_cal_service_id(&self.service_id)?;
        validate_la_cal_publish_rate("position_hz", self.position_hz)?;
        validate_la_cal_publish_rate("prd_hz", self.prd_hz)
    }

    /// Resolve the UUIDv5 namespace from `SUPERCELL_NAMESPACE_UUID`, `NAMESPACE_UUID`,
    /// config, or [`DEFAULT_NAMESPACE_UUID`].
    pub fn resolve_namespace(&self) -> Result<Uuid> {
        self.resolve_namespace_from(|key| std::env::var(key).ok())
    }

    /// Resolve the UUIDv5 namespace using an injected environment lookup function.
    pub fn resolve_namespace_from<F>(&self, get_env: F) -> Result<Uuid>
    where
        F: Fn(&str) -> Option<String>,
    {
        if let Some((var_name, raw)) =
            first_non_empty_env(&get_env, &["SUPERCELL_NAMESPACE_UUID", "NAMESPACE_UUID"])
        {
            raw.parse::<Uuid>().map_err(|e| {
                anyhow::anyhow!("{var_name} environment variable must be a valid UUID string: {e}")
            })
        } else {
            Ok(self.namespace_uuid.unwrap_or(DEFAULT_NAMESPACE_UUID))
        }
    }

    /// Resolve the mission name from `SUPERCELL_MISSION_NAME`, `MISSION_NAME`,
    /// config, or `"mission"`.
    pub fn resolve_mission_name(&self) -> String {
        self.resolve_mission_name_from(|key| std::env::var(key).ok())
    }

    /// Resolve the mission name using an injected environment lookup function.
    pub fn resolve_mission_name_from<F>(&self, get_env: F) -> String
    where
        F: Fn(&str) -> Option<String>,
    {
        first_non_empty_env(&get_env, &["SUPERCELL_MISSION_NAME", "MISSION_NAME"])
            .map(|(_, value)| value)
            .or_else(|| {
                self.mission_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
            })
            .unwrap_or_else(|| "mission".to_string())
    }

    /// Resolve the deterministic UUIDv5 `ServiceID` from the active namespace and `service_id`.
    pub fn resolve_service_uuid(&self) -> Result<Uuid> {
        self.resolve_service_uuid_from(|key| std::env::var(key).ok())
    }

    /// Resolve the deterministic UUIDv5 `ServiceID` using an injected environment lookup function.
    pub fn resolve_service_uuid_from<F>(&self, get_env: F) -> Result<Uuid>
    where
        F: Fn(&str) -> Option<String>,
    {
        let namespace = self.resolve_namespace_from(get_env)?;
        Ok(Uuid::new_v5(&namespace, self.service_id.as_bytes()))
    }

    /// Resolve `SystemID`, `SubsystemID`, and `MissionID` using explicit overrides or UUIDv5 generation.
    pub fn resolve_uuids(&self) -> Result<(Uuid, Uuid, Uuid)> {
        self.resolve_uuids_from(|key| std::env::var(key).ok())
    }

    /// Resolve `SystemID`, `SubsystemID`, and `MissionID` using an injected environment lookup function.
    pub fn resolve_uuids_from<F>(&self, get_env: F) -> Result<(Uuid, Uuid, Uuid)>
    where
        F: Fn(&str) -> Option<String>,
    {
        let namespace = self.resolve_namespace_from(&get_env)?;

        let system_uuid = self.system_uuid.unwrap_or_else(|| {
            let system_name = self.system_name.as_deref().unwrap_or("supercell");
            Uuid::new_v5(&namespace, system_name.as_bytes())
        });

        let subsystem_uuid = self.subsystem_uuid.unwrap_or_else(|| {
            let subsystem_name = self
                .subsystem_name
                .as_deref()
                .unwrap_or("supercell.platform");
            Uuid::new_v5(&namespace, subsystem_name.as_bytes())
        });

        let mission_name = self.resolve_mission_name_from(&get_env);
        let mission_uuid = Uuid::new_v5(&namespace, mission_name.as_bytes());

        Ok((system_uuid, subsystem_uuid, mission_uuid))
    }
}

/// Validate that the LA-CAL service ID is a valid OWP identifier.
pub fn validate_la_cal_service_id(service_id: &str) -> Result<()> {
    if sleet_types::owp::validate_identifier(service_id) {
        return Ok(());
    }

    bail!("invalid oms.la-cal.service_id='{service_id}'; expected a valid OWP identifier")
}

/// Validate that an LA-CAL publish rate is strictly positive.
pub fn validate_la_cal_publish_rate(name: &str, hz: f64) -> Result<()> {
    if hz > 0.0 {
        return Ok(());
    }

    bail!("invalid oms.la-cal.{name}={hz}; expected a positive value")
}

/// Validate that the log format is strictly "text" or "json".
pub fn validate_log_format(format: &str) -> Result<()> {
    if format == "text" || format == "json" {
        return Ok(());
    }

    bail!("invalid log_format='{format}'; expected 'text' or 'json'")
}

/// Validate that simulation tick rate is strictly positive.
pub fn validate_tick_hz(tick_hz: f64) -> Result<()> {
    if tick_hz > 0.0 {
        return Ok(());
    }

    bail!("invalid tick_hz={tick_hz}; expected a positive value")
}

/// Validate that waypoint threshold radius is strictly positive.
pub fn validate_waypoint_threshold_m(waypoint_threshold_m: f64) -> Result<()> {
    if waypoint_threshold_m > 0.0 {
        return Ok(());
    }

    bail!("invalid waypoint_threshold_m={waypoint_threshold_m}; expected a positive value")
}

/// Validate that DIS entity identifier triplets are unique across the scenario.
pub fn validate_unique_dis_entity_triplets(entities: &EntitiesConfig) -> Result<()> {
    let mut seen_triplets: HashSet<(u16, u16, u16)> = HashSet::new();

    for entity in entities.iter_all() {
        let base = entity.base();
        let triplet = (base.site_id, base.application_id, base.entity_id);
        if seen_triplets.insert(triplet) {
            continue;
        }

        bail!(
            "duplicate DIS Entity ID ({}, {}, {}) for entity '{}'; expected unique (site_id, application_id, entity_id) triplets",
            base.site_id,
            base.application_id,
            base.entity_id,
            base.name
        );
    }

    Ok(())
}

/// DIS Entity Type record — seven-field classification per IEEE 1278.1.
///
/// All fields default to 0 if omitted in TOML.
#[derive(Debug, Clone, Copy, Default, Deserialize)]
pub struct EntityTypeConfig {
    /// Entity kind (1 = Platform, 2 = Munition, 5 = Cultural Feature, …)
    #[serde(default)]
    pub kind: u8,
    /// Domain (1 = Land, 2 = Air, 3 = Surface, …)
    #[serde(default)]
    pub domain: u8,
    /// Country code (225 = USA per SISO-REF-010)
    #[serde(default)]
    pub country: u16,
    /// Category within kind+domain
    #[serde(default)]
    pub category: u8,
    /// Subcategory within category
    #[serde(default)]
    pub subcategory: u8,
    /// Specific variant within subcategory
    #[serde(default)]
    pub specific: u8,
    /// Extra discrimination
    #[serde(default)]
    pub extra: u8,
}

impl EntityTypeConfig {
    /// Convert to the domain-level [`DisEntityType`].
    pub fn to_dis_entity_type(self) -> DisEntityType {
        DisEntityType {
            kind: self.kind,
            domain: self.domain,
            country: self.country,
            category: self.category,
            subcategory: self.subcategory,
            specific: self.specific,
            extra: self.extra,
        }
    }
}

/// Top-level entity container structurally separated by role.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntitiesConfig {
    /// JSBSim flying entity config for the primary blue aircraft.
    pub ownship: FlyingEntityConfig,
    /// JSBSim flying entity config for other aircraft.
    #[serde(default)]
    pub moving: Vec<FlyingEntityConfig>,
    /// Fixed position entities.
    #[serde(default, rename = "static")]
    pub static_: Vec<FixedEntityConfig>,
}

impl EntitiesConfig {
    /// Returns an iterator over all configured entities.
    pub fn iter_all(&self) -> impl Iterator<Item = EntityRef<'_>> {
        let ownship = std::iter::once(EntityRef::Flying(&self.ownship));
        let moving = self.moving.iter().map(EntityRef::Flying);
        let static_ = self.static_.iter().map(EntityRef::Fixed);
        ownship.chain(moving).chain(static_)
    }
}

/// A reference to any entity type in the scenario.
pub enum EntityRef<'a> {
    /// A flying entity config reference.
    Flying(&'a FlyingEntityConfig),
    /// A fixed entity config reference.
    Fixed(&'a FixedEntityConfig),
}

impl<'a> EntityRef<'a> {
    /// Access the base DIS properties common to all entities.
    pub fn base(&self) -> &'a EntityBaseConfig {
        match self {
            Self::Flying(f) => &f.base,
            Self::Fixed(f) => &f.base,
        }
    }
}

/// Common DIS identity fields shared by every entity kind.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntityBaseConfig {
    /// DIS Entity ID — must be unique within the scenario.
    pub entity_id: u16,
    /// DIS Site ID.
    pub site_id: u16,
    /// DIS Application ID.
    pub application_id: u16,
    /// DIS Force ID (0 = Other, 1 = Friendly, 2 = Opposing, 3 = Neutral).
    pub force_id: u8,
    /// Human-readable name for logging/debugging.
    pub name: String,
    /// DIS Entity Type (kind/domain/country/category/subcategory/specific/extra).
    /// Defaults to all zeros if omitted.
    #[serde(default)]
    pub entity_type: EntityTypeConfig,
}

impl EntityBaseConfig {
    /// Validate schema-level DIS contracts for this entity.
    pub fn validate_dis_contracts(&self) -> Result<()> {
        validate_force_id(self.force_id)
    }
}

/// A JSBSim-backed flying aircraft.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FlyingEntityConfig {
    /// Common DIS identity properties.
    #[serde(flatten)]
    pub base: EntityBaseConfig,
    /// Aircraft model name passed to JSBSim (e.g. "c172p").
    pub aircraft: String,
    /// How to connect to the JSBSim instance.
    pub jsbsim: JsbsimConnectionMode,
    /// Optional sequence of waypoints used by runtime waypoint-following setpoint control.
    pub flight_plan: Option<Vec<Waypoint>>,
}

/// A fixed ground site that publishes a static EntityStatePdu each tick.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FixedEntityConfig {
    /// Common DIS identity properties.
    #[serde(flatten)]
    pub base: EntityBaseConfig,
    /// WGS-84 geodetic latitude in degrees.
    pub latitude_deg: f64,
    /// WGS-84 geodetic longitude in degrees.
    pub longitude_deg: f64,
    /// Altitude above mean sea level in metres.
    pub altitude_m: f64,
}

/// Validate a DIS Force ID against supported enum values.
///
/// SuperCell accepts values 0..=3 (`Other`, `Friendly`, `Opposing`, `Neutral`).
/// Any other value is considered an invalid scenario contract.
pub fn validate_force_id(force_id: u8) -> Result<()> {
    if matches!(force_id, 0..=3) {
        return Ok(());
    }

    bail!(
        "invalid DIS force_id={force_id}; expected one of 0 (Other), 1 (Friendly), 2 (Opposing), 3 (Neutral)"
    )
}

/// A single waypoint in a flight plan.
#[derive(Debug, Clone, Deserialize)]
pub struct Waypoint {
    /// WGS-84 geodetic latitude in degrees.
    pub latitude_deg: f64,
    /// WGS-84 geodetic longitude in degrees.
    pub longitude_deg: f64,
    /// Altitude above mean sea level in metres.
    pub altitude_m: f64,
}

/// Selects between localhost compatibility mode and explicit remote
/// connection mode for the JSBSim TCP console.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type")]
pub enum JsbsimConnectionMode {
    /// Compatibility mode: connect to a JSBSim TCP console on localhost.
    ///
    /// `jsbsim_root` is retained for config compatibility and is not consumed
    /// by the runtime connection path.
    Spawn {
        /// Optional JSBSim root path retained for config compatibility.
        jsbsim_root: Option<PathBuf>,
        /// TCP port on `127.0.0.1` for the JSBSim console.
        /// Defaults to 5556.
        port: Option<u16>,
    },
    /// Connect to an already-running JSBSim TCP console server.
    Remote {
        /// Host and port, e.g. `"127.0.0.1:5556"`.
        address: String,
    },
}

/// FlightGear bridge configuration — optional; omit to disable the bridge.
#[derive(Debug, Clone, Deserialize)]
pub struct FlightGearConfig {
    /// UDP address to send FGNetFDM packets to (e.g. "127.0.0.1").
    pub fdm_send_addr: String,
    /// UDP port to send FGNetFDM packets to.
    #[serde(default = "default_fg_fdm_send_port")]
    pub fdm_send_port: u16,
    /// Local address to bind for receiving FGNetCtrls packets (e.g. "0.0.0.0").
    pub ctrls_recv_addr: String,
    /// Local UDP port to receive FGNetCtrls packets on.
    #[serde(default = "default_fg_ctrls_recv_port")]
    pub ctrls_recv_port: u16,
    /// Manual override aggression factor (1–10).
    /// 1 = gentle (slow heading/altitude response), 10 = aggressive (fast response).
    /// Default: 5.
    #[serde(default = "default_override_aggression")]
    pub override_aggression: u8,
    /// Throttle threshold used for manual-override mode transitions.
    ///
    /// Runtime engages manual override when throttle is greater than this value
    /// and disengages when throttle is less than this value.
    /// Default: 0.05.
    #[serde(default = "default_autopilot_threshold")]
    pub autopilot_threshold: f64,
    /// Maximum age in seconds of the most recent valid FG controls packet while
    /// manual override stays active.
    ///
    /// Runtime disengages manual override after this timeout expires with no
    /// fresh controls packet. `0.0` means manual override disengages on the
    /// first tick that does not receive controls.
    /// Default: 1.0.
    #[serde(default = "default_override_timeout_secs")]
    pub override_timeout_secs: f64,
}

fn default_override_aggression() -> u8 {
    5
}

fn default_autopilot_threshold() -> f64 {
    0.05
}

fn default_override_timeout_secs() -> f64 {
    1.0
}

impl FlightGearConfig {
    /// Validate runtime contracts for FlightGear configuration values.
    pub fn validate_runtime_contracts(&self) -> Result<()> {
        validate_override_timeout_secs(self.override_timeout_secs)
    }
}

/// Validate that the FlightGear manual-override timeout is non-negative.
///
/// `0.0` is supported and means immediate disengage on the first tick without
/// controls data.
pub fn validate_override_timeout_secs(timeout_secs: f64) -> Result<()> {
    if timeout_secs >= 0.0 {
        return Ok(());
    }

    bail!("invalid flightgear.override_timeout_secs={timeout_secs}; expected a non-negative value")
}

/// DIS network and exercise configuration.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DisConfig {
    /// Multicast group address (e.g. `"239.1.2.3"`)
    pub multicast_addr: String,
    /// UDP port
    pub port: u16,
    /// DIS exercise ID (8-bit field in DIS PDU header)
    pub exercise_id: u8,
    /// IP_MULTICAST_TTL socket option; defaults to 1 (link-local)
    pub ttl: Option<u32>,
    /// Local interface address for multicast send (e.g. "127.0.0.1" for loopback,
    /// "0.0.0.0" or omit for OS default). Useful for local testing where
    /// multicast loopback only works on the loopback interface.
    pub multicast_iface: Option<String>,
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_log_format_accepts_valid() {
        assert!(validate_log_format("text").is_ok());
        assert!(validate_log_format("json").is_ok());
    }

    #[test]
    fn validate_log_format_rejects_invalid() {
        let err = validate_log_format("yaml").unwrap_err();
        assert_eq!(
            err.to_string(),
            "invalid log_format='yaml'; expected 'text' or 'json'"
        );
    }

    #[test]
    fn default_log_format_is_text() {
        let toml_str = r#"
            tick_hz = 10.0
            [dis]
            multicast_addr = "239.1.2.3"
            port = 3000
            exercise_id = 1
            [entities.ownship]
            entity_id = 2
            site_id = 1
            application_id = 1
            force_id = 1
            name = "flying1"
            aircraft = "c172x"
            [entities.ownship.jsbsim]
            type = "Remote"
            address = "127.0.0.1:5556"
            [[entities.static]]
            entity_id = 1
            site_id = 1
            application_id = 1
            force_id = 1
            name = "fixed1"
            latitude_deg = 0.0
            longitude_deg = 0.0
            altitude_m = 0.0
        "#;
        let config: SupercellConfig = toml::from_str(toml_str).unwrap();
        assert_eq!(config.log_format, "text");
        assert!(config.validate_runtime_contracts().is_ok());
    }

    #[test]
    fn parse_json_log_format() {
        let toml_str = r#"
            log_format = "json"
            tick_hz = 10.0
            [dis]
            multicast_addr = "239.1.2.3"
            port = 3000
            exercise_id = 1
            [entities.ownship]
            entity_id = 2
            site_id = 1
            application_id = 1
            force_id = 1
            name = "flying1"
            aircraft = "c172x"
            [entities.ownship.jsbsim]
            type = "Remote"
            address = "127.0.0.1:5556"
            [[entities.static]]
            entity_id = 1
            site_id = 1
            application_id = 1
            force_id = 1
            name = "fixed1"
            latitude_deg = 0.0
            longitude_deg = 0.0
            altitude_m = 0.0
        "#;
        let config: SupercellConfig = toml::from_str(toml_str).unwrap();
        assert_eq!(config.log_format, "json");
        assert!(config.validate_runtime_contracts().is_ok());
    }

    fn base_la_cal() -> LaCalConfig {
        LaCalConfig {
            ws_url: "ws://127.0.0.1:8080/owp".to_string(),
            service_id: "supercell".to_string(),
            system_uuid: None,
            subsystem_uuid: None,
            namespace_uuid: None,
            system_name: None,
            subsystem_name: None,
            mission_name: None,
            classification: ClassificationEnum::U,
            owner_producer: OwnerProducerEnum::Usa,
            position_hz: 10.0,
            prd_hz: 2.0,
        }
    }

    #[test]
    fn resolve_uuids_uses_defaults() {
        let la_cal = base_la_cal();
        let (sys, sub, mis) = la_cal.resolve_uuids_from(|_| None).unwrap();

        assert_eq!(sys, Uuid::new_v5(&DEFAULT_NAMESPACE_UUID, b"supercell"));
        assert_eq!(
            sub,
            Uuid::new_v5(&DEFAULT_NAMESPACE_UUID, b"supercell.platform")
        );
        assert_eq!(mis, Uuid::new_v5(&DEFAULT_NAMESPACE_UUID, b"mission"));
    }

    #[test]
    fn resolve_uuids_uses_explicit_namespace() {
        let custom_namespace = Uuid::parse_str("11111111-1111-1111-1111-111111111111").unwrap();
        let la_cal = LaCalConfig {
            namespace_uuid: Some(custom_namespace),
            system_name: Some("test_sys".to_string()),
            subsystem_name: Some("test_sub".to_string()),
            mission_name: Some("test_mission".to_string()),
            ..base_la_cal()
        };

        let (sys, sub, mis) = la_cal.resolve_uuids_from(|_| None).unwrap();

        assert_eq!(sys, Uuid::new_v5(&custom_namespace, b"test_sys"));
        assert_eq!(sub, Uuid::new_v5(&custom_namespace, b"test_sub"));
        assert_eq!(mis, Uuid::new_v5(&custom_namespace, b"test_mission"));
    }

    #[test]
    fn resolve_uuids_respects_explicit_overrides() {
        let explicit_sys = Uuid::parse_str("22222222-2222-2222-2222-222222222222").unwrap();
        let explicit_sub = Uuid::parse_str("33333333-3333-3333-3333-333333333333").unwrap();
        let la_cal = LaCalConfig {
            system_uuid: Some(explicit_sys),
            subsystem_uuid: Some(explicit_sub),
            ..base_la_cal()
        };

        let (sys, sub, _mis) = la_cal.resolve_uuids_from(|_| None).unwrap();

        assert_eq!(sys, explicit_sys);
        assert_eq!(sub, explicit_sub);
    }

    #[test]
    fn resolve_namespace_env_precedence_and_empty_normalization() {
        let cfg_ns = Uuid::parse_str("11111111-1111-1111-1111-111111111111").unwrap();
        let shared_ns = Uuid::parse_str("22222222-2222-2222-2222-222222222222").unwrap();
        let supercell_ns = Uuid::parse_str("33333333-3333-3333-3333-333333333333").unwrap();
        let la_cal = LaCalConfig {
            namespace_uuid: Some(cfg_ns),
            ..base_la_cal()
        };

        // SUPERCELL_NAMESPACE_UUID beats NAMESPACE_UUID and config.
        let resolved = la_cal
            .resolve_namespace_from(|k| match k {
                "SUPERCELL_NAMESPACE_UUID" => Some(format!("  {supercell_ns}  ")),
                "NAMESPACE_UUID" => Some(shared_ns.to_string()),
                _ => None,
            })
            .unwrap();
        assert_eq!(resolved, supercell_ns);

        // Empty/whitespace-only SUPERCELL_NAMESPACE_UUID falls through to NAMESPACE_UUID.
        let resolved = la_cal
            .resolve_namespace_from(|k| match k {
                "SUPERCELL_NAMESPACE_UUID" => Some("   ".to_string()),
                "NAMESPACE_UUID" => Some(shared_ns.to_string()),
                _ => None,
            })
            .unwrap();
        assert_eq!(resolved, shared_ns);

        // Empty/whitespace-only env vars never fail startup and fall back to config/default.
        let resolved = la_cal
            .resolve_namespace_from(|k| match k {
                "SUPERCELL_NAMESPACE_UUID" => Some(String::new()),
                "NAMESPACE_UUID" => Some(" \t\n ".to_string()),
                _ => None,
            })
            .unwrap();
        assert_eq!(resolved, cfg_ns);

        let default_resolved = base_la_cal()
            .resolve_namespace_from(|k| match k {
                "SUPERCELL_NAMESPACE_UUID" | "NAMESPACE_UUID" => Some(String::new()),
                _ => None,
            })
            .unwrap();
        assert_eq!(default_resolved, DEFAULT_NAMESPACE_UUID);

        // Invalid non-empty env var returns an error naming the env var.
        let err = la_cal
            .resolve_namespace_from(|k| match k {
                "SUPERCELL_NAMESPACE_UUID" => Some("not-a-uuid".to_string()),
                _ => None,
            })
            .unwrap_err();
        assert!(
            err.to_string().contains("SUPERCELL_NAMESPACE_UUID"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn resolve_mission_name_env_precedence_and_empty_normalization() {
        let la_cal = LaCalConfig {
            mission_name: Some("config-mission".to_string()),
            ..base_la_cal()
        };

        // SUPERCELL_MISSION_NAME beats MISSION_NAME and config.
        let name = la_cal.resolve_mission_name_from(|k| match k {
            "SUPERCELL_MISSION_NAME" => Some("  alpha  ".to_string()),
            "MISSION_NAME" => Some("beta".to_string()),
            _ => None,
        });
        assert_eq!(name, "alpha");

        // Empty/whitespace-only SUPERCELL_MISSION_NAME falls through to MISSION_NAME.
        let name = la_cal.resolve_mission_name_from(|k| match k {
            "SUPERCELL_MISSION_NAME" => Some("   ".to_string()),
            "MISSION_NAME" => Some(" beta ".to_string()),
            _ => None,
        });
        assert_eq!(name, "beta");

        // Empty/whitespace-only env vars fall back to config, then "mission".
        let name = la_cal.resolve_mission_name_from(|k| match k {
            "SUPERCELL_MISSION_NAME" => Some(String::new()),
            "MISSION_NAME" => Some("   ".to_string()),
            _ => None,
        });
        assert_eq!(name, "config-mission");

        let default_name = LaCalConfig {
            mission_name: Some("   ".to_string()),
            ..base_la_cal()
        }
        .resolve_mission_name_from(|k| match k {
            "SUPERCELL_MISSION_NAME" | "MISSION_NAME" => Some(String::new()),
            _ => None,
        });
        assert_eq!(default_name, "mission");
    }

    #[test]
    fn resolve_admin_bind_addr_applies_env_override() {
        let mut cfg: SupercellConfig =
            toml::from_str(include_str!("../config/default.toml")).expect("default.toml parses");
        assert_eq!(
            cfg.resolve_admin_bind_addr_from(|_| None).unwrap(),
            Some("127.0.0.1:21300".to_string())
        );
        assert_eq!(
            cfg.resolve_admin_bind_addr_from(|k| match k {
                "SUPERCELL_ADMIN_ADDRESS" => Some(" 0.0.0.0 ".to_string()),
                _ => None,
            })
            .unwrap(),
            Some("0.0.0.0:21300".to_string())
        );
        assert!(
            cfg.resolve_admin_bind_addr_from(|k| match k {
                "SUPERCELL_ADMIN_ADDRESS" => Some("not-an-ip".to_string()),
                _ => None,
            })
            .is_err()
        );
        cfg.admin_bind_addr = None;
        assert_eq!(
            cfg.resolve_admin_bind_addr_from(|_| Some("0.0.0.0".to_string()))
                .unwrap(),
            None
        );
    }
}
