//! JSBSim TCP console client and FDM adapter.
//!
//! Implements line-oriented `set`, `get`, and `iterate` command handling with timeout-bound I/O.

use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use tracing::{debug, warn};

use crate::config::{FlyingEntityConfig, JsbsimConnectionMode};
use crate::entity::{DisEntityType, EntityState};

// ─── Constants ───────────────────────────────────────────────────────────────

const FT_TO_M: f64 = 0.3048;
const FPS_TO_MPS: f64 = 0.3048;
const TCP_TIMEOUT: Duration = Duration::from_secs(2);
/// Longer timeout for iterate commands during engine spool (many frames).
const ITERATE_TIMEOUT: Duration = Duration::from_secs(30);
const SIMULATION_HZ: u32 = 400;
const DEFAULT_FUEL_TANK_CONTENTS_LBS: f64 = 130.0;
const FUEL_RESERVE_PROPS: &[(&str, f64)] = &[
    ("propulsion/fuel_freeze", 1.0),
    (
        "propulsion/tank[0]/contents-lbs",
        DEFAULT_FUEL_TANK_CONTENTS_LBS,
    ),
    (
        "propulsion/tank[1]/contents-lbs",
        DEFAULT_FUEL_TANK_CONTENTS_LBS,
    ),
];

#[cfg(not(test))]
const STEP_SYNC_TIMEOUT: Duration = Duration::from_secs(2);
#[cfg(test)]
const STEP_SYNC_TIMEOUT: Duration = Duration::from_millis(50);

#[cfg(not(test))]
const STARTUP_SYNC_TIMEOUT: Duration = ITERATE_TIMEOUT;
#[cfg(test)]
const STARTUP_SYNC_TIMEOUT: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug)]
struct StartupPolicy {
    startup_max_attempts: usize,
    connect_retry_window: Duration,
    connect_retry_interval: Duration,
    connect_cancel_poll_interval: Duration,
    reconnect_wait: Duration,
}

impl StartupPolicy {
    const fn production() -> Self {
        Self {
            startup_max_attempts: 3,
            connect_retry_window: Duration::from_secs(15),
            connect_retry_interval: Duration::from_secs(1),
            connect_cancel_poll_interval: Duration::from_millis(100),
            reconnect_wait: Duration::from_secs(5),
        }
    }
}

// ─── FdmHandle trait ─────────────────────────────────────────────────────────

/// Abstraction over a flight dynamics model connection.
pub trait FdmHandle {
    /// Called once before the tick loop (no-op for Remote connections).
    fn start(&mut self) -> Result<()>;

    /// Advance the simulation by `dt_sec` seconds worth of internal frames.
    fn step(&mut self, dt_sec: f64) -> Result<()>;

    /// Read the current kinematic state from the simulator.
    fn read_state(&mut self) -> Result<EntityState>;

    /// Set a named simulator property to `value`.
    fn set_property(&mut self, name: &str, value: f64) -> Result<()>;

    /// Set multiple simulator properties in slice order.
    fn set_properties(&mut self, properties: &[(&str, f64)]) -> Result<()> {
        for &(name, value) in properties {
            self.set_property(name, value)?;
        }
        Ok(())
    }

    /// Read a named simulator property.
    fn get_property(&mut self, name: &str) -> Result<f64>;
}

// ─── JsbsimConnection ───────────────────────────────────────────────────────

/// Low-level TCP connection to a single JSBSim console.
struct JsbsimConnection {
    reader: BufReader<TcpStream>,
    writer: TcpStream,
    line_buf: String,
}

fn sleep_with_cancel(
    running: &AtomicBool,
    total: Duration,
    poll_interval: Duration,
    context: &str,
) -> Result<()> {
    let start = Instant::now();
    while start.elapsed() < total {
        if !running.load(Ordering::SeqCst) {
            return Err(anyhow!("{context}: cancelled"));
        }
        let remaining = total.saturating_sub(start.elapsed());
        let chunk = remaining.min(poll_interval);
        std::thread::sleep(chunk);
    }
    Ok(())
}

impl JsbsimConnection {
    fn connect_with_policy(
        address: &str,
        running: &AtomicBool,
        policy: &StartupPolicy,
    ) -> Result<Self> {
        let deadline = Instant::now() + policy.connect_retry_window;
        let stream = loop {
            if !running.load(Ordering::SeqCst) {
                return Err(anyhow!("TCP connect to JSBSim at {address}: cancelled"));
            }

            let resolve_and_connect = || -> Result<TcpStream> {
                let addr = address
                    .to_socket_addrs()
                    .context("resolve JSBSim address")?
                    .next()
                    .context("no JSBSim address resolved")?;

                TcpStream::connect_timeout(&addr, Duration::from_millis(500))
                    .map_err(anyhow::Error::from)
            };

            match resolve_and_connect() {
                Ok(s) => break s,
                Err(e) => {
                    if Instant::now() > deadline {
                        return Err(anyhow!(
                            "TCP connect to JSBSim at {address}: {e} (retries exhausted)"
                        ));
                    }
                    debug!(%address, "JSBSim not ready, retrying...");
                    sleep_with_cancel(
                        running,
                        policy.connect_retry_interval,
                        policy.connect_cancel_poll_interval,
                        "JSBSim connect retry wait",
                    )?;
                }
            }
        };
        stream
            .set_read_timeout(Some(TCP_TIMEOUT))
            .context("set TCP read timeout")?;

        let writer = stream.try_clone().context("clone TCP stream")?;
        let mut conn = Self {
            reader: BufReader::new(stream),
            writer,
            line_buf: String::with_capacity(256),
        };

        // Consume optional initial prompt/banner chatter.
        conn.drain_connect_banner();
        Ok(conn)
    }

    /// Read one meaningful response line, skipping empty lines, prompts, and
    /// connection banner chatter.
    fn read_response(&mut self) -> Result<String> {
        loop {
            self.line_buf.clear();
            let n = self
                .reader
                .read_line(&mut self.line_buf)
                .context("TCP read from JSBSim")?;
            if n == 0 {
                return Err(anyhow!("JSBSim TCP connection closed"));
            }
            let trimmed = self.line_buf.trim();
            if trimmed.is_empty() || trimmed == "JSBSim>" {
                continue;
            }
            if trimmed.starts_with("Connected to JSBSim") {
                continue;
            }
            return Ok(trimmed.to_string());
        }
    }

    /// Drain optional connection banner / prompt lines without requiring them.
    fn drain_connect_banner(&mut self) {
        loop {
            self.line_buf.clear();
            match self.reader.read_line(&mut self.line_buf) {
                Ok(0) => break,
                Ok(_) => {
                    let trimmed = self.line_buf.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if trimmed == "JSBSim>" {
                        break;
                    }
                    if trimmed.starts_with("Connected to JSBSim") {
                        continue;
                    }
                    // Unknown banner line; stop draining so command path can
                    // process subsequent lines normally.
                    break;
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock || e.kind() == ErrorKind::TimedOut => {
                    break;
                }
                Err(e) => {
                    debug!(error = %e, "JSBSim connect-banner drain failed; continuing");
                    break;
                }
            }
        }
    }

    /// Send a command and return the response line.
    fn command(&mut self, cmd: &str) -> Result<String> {
        self.writer
            .write_all(cmd.as_bytes())
            .context("TCP write to JSBSim")?;
        self.read_response()
    }

    /// `get <property>` → parse the value as f64.
    fn get_f64(&mut self, property: &str) -> Result<f64> {
        let resp = self.command(&format!("get {property}\n"))?;
        Self::parse_get_response(property, &resp)
    }

    /// Parse a "property = value" response into f64.
    fn parse_get_response(property: &str, resp: &str) -> Result<f64> {
        let (actual_property, value_str) = resp
            .split_once('=')
            .ok_or_else(|| anyhow!("bad get response for '{property}': {resp}"))?;

        // Some JSBSim builds include an inline prompt prefix, e.g.:
        // "JSBSim> simulation/sim-time-sec = 1.5"
        // Accept both prefixed and non-prefixed variants.
        let mut actual_property = actual_property.trim();
        while let Some(rest) = actual_property.strip_prefix("JSBSim>") {
            actual_property = rest.trim_start();
        }
        // Be tolerant of prompt/banners that prepend text before "JSBSim>".
        if let Some((_, rest)) = actual_property.rsplit_once("JSBSim>") {
            actual_property = rest.trim_start();
        }

        if actual_property != property {
            return Err(anyhow!(
                "property mismatch: expected '{property}', got '{actual_property}' (response: {resp})"
            ));
        }

        let value_str = value_str.trim();
        value_str
            .parse::<f64>()
            .map_err(|e| anyhow!("parse '{property}' value '{value_str}': {e}"))
    }

    /// Pipeline multiple `get` commands: send all at once, then read all responses.
    /// Returns values in the same order as `properties`.
    fn batch_get(&mut self, properties: &[&str]) -> Result<Vec<f64>> {
        // Send all get commands without waiting for responses
        for prop in properties {
            self.writer
                .write_all(format!("get {prop}\n").as_bytes())
                .context("TCP write to JSBSim (batch)")?;
        }
        // Read all responses in order
        let mut values = Vec::with_capacity(properties.len());
        for prop in properties {
            let resp = self.read_response()?;
            values.push(Self::parse_get_response(prop, &resp)?);
        }
        Ok(values)
    }

    /// `set <property> <value>` → verify "set successful".
    fn set(&mut self, property: &str, value: f64) -> Result<()> {
        let resp = self.command(&format!("set {property} {value}\n"))?;
        if !resp.ends_with("set successful") {
            return Err(anyhow!("set '{property}' failed: {resp}"));
        }
        Ok(())
    }

    /// Pipeline multiple `set` commands in order and verify every `"set successful"` reply.
    /// On error, unread replies may remain in flight, so the connection must not be reused.
    fn set_batch(&mut self, properties: &[(&str, f64)]) -> Result<()> {
        use std::fmt::Write as _;

        if properties.is_empty() {
            return Ok(());
        }
        let mut wire = String::with_capacity(properties.len() * 48);
        for &(name, value) in properties {
            writeln!(&mut wire, "set {name} {value}")?;
        }
        self.writer
            .write_all(wire.as_bytes())
            .context("write JSBSim control batch")?;
        for &(name, _) in properties {
            let reply = self
                .read_response()
                .with_context(|| format!("awaiting set '{name}'"))?;
            let mut ack = reply.trim();
            while let Some(body) = ack.strip_prefix("JSBSim>") {
                ack = body.trim_start();
            }
            if ack != "set successful" {
                return Err(anyhow!("set '{name}' failed: {reply}"));
            }
        }
        Ok(())
    }

    /// `iterate <n>` → verify "Iterations performed".
    fn iterate(&mut self, frames: i32) -> Result<()> {
        let resp = self.command(&format!("iterate {frames}\n"))?;
        if !resp.ends_with("Iterations performed") {
            return Err(anyhow!("iterate {frames} failed: {resp}"));
        }
        Ok(())
    }

    /// Like `iterate`, but temporarily raises the read timeout to
    /// `ITERATE_TIMEOUT` for long-running spool/trim commands and waits until
    /// `simulation/sim-time-sec` reflects the requested frames.
    fn iterate_slow(&mut self, frames: i32) -> Result<()> {
        let before = self.get_f64("simulation/sim-time-sec")?;
        self.reader
            .get_ref()
            .set_read_timeout(Some(ITERATE_TIMEOUT))
            .context("set iterate timeout")?;
        let result = self.iterate(frames);
        let _ = self.reader.get_ref().set_read_timeout(Some(TCP_TIMEOUT));
        result?;

        let target = before + f64::from(frames) / f64::from(SIMULATION_HZ);
        let deadline = Instant::now() + STARTUP_SYNC_TIMEOUT;
        loop {
            let actual = self.get_f64("simulation/sim-time-sec")?;
            if actual >= target - 0.0001 {
                debug!(frames, before, actual, "startup iterate sync complete");
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(anyhow!(
                    "timeout waiting for JSBSim startup iterate({frames}) (target={target}, current={actual})"
                ));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

// ─── JsbsimHandle ────────────────────────────────────────────────────────────

/// High-level handle to a JSBSim instance, implementing [`FdmHandle`].
pub struct JsbsimHandle {
    conn: JsbsimConnection,
    entity_id: u16,
    site_id: u16,
    application_id: u16,
    force_id: u8,
    entity_type: DisEntityType,
}

impl JsbsimHandle {
    /// Connect to a JSBSim instance as described by `config`.
    ///
    /// Uses an always-true cancellation flag for callers that do not need startup cancellation.
    pub fn new(config: &FlyingEntityConfig) -> Result<Self> {
        let running = AtomicBool::new(true);
        Self::new_with_running(config, &running)
    }

    /// Connect to a JSBSim instance as described by `config` while honoring
    /// cancellation via `running`.
    pub fn new_with_running(config: &FlyingEntityConfig, running: &AtomicBool) -> Result<Self> {
        Self::new_with_policy(config, running, &StartupPolicy::production())
    }

    fn new_with_policy(
        config: &FlyingEntityConfig,
        running: &AtomicBool,
        policy: &StartupPolicy,
    ) -> Result<Self> {
        let jsbsim_mode = &config.jsbsim;

        let address = match jsbsim_mode {
            JsbsimConnectionMode::Remote { address } => address.clone(),
            JsbsimConnectionMode::Spawn { port, .. } => {
                // Support Spawn config for backwards compatibility — connect
                // to localhost on the configured port. The actual JSBSim
                // process is started externally (e.g. by compose).
                let p = port.unwrap_or(5556);
                format!("127.0.0.1:{p}")
            }
        };

        let mut last_error: Option<anyhow::Error> = None;

        for attempt in 0..policy.startup_max_attempts {
            if !running.load(Ordering::SeqCst) {
                return Err(anyhow!(
                    "entity {}: startup cancelled before connect attempt",
                    config.base.entity_id
                ));
            }

            debug!(%address, entity_id = config.base.entity_id, attempt, "connecting to JSBSim");

            let conn = match JsbsimConnection::connect_with_policy(&address, running, policy) {
                Ok(conn) => conn,
                Err(e) => {
                    last_error = Some(e.context(format!(
                        "entity {}: JSBSim connect attempt {} failed",
                        config.base.entity_id,
                        attempt + 1
                    )));
                    continue;
                }
            };

            let mut handle = Self {
                conn,
                entity_id: config.base.entity_id,
                site_id: config.base.site_id,
                application_id: config.base.application_id,
                force_id: config.base.force_id,
                entity_type: config.base.entity_type.to_dis_entity_type(),
            };

            let startup_result = handle.run_startup().with_context(|| {
                format!("entity {} startup sequence failed", config.base.entity_id)
            });

            let post_trim_result = match startup_result {
                Ok(()) => handle
                    .conn
                    .get_f64("simulation/sim-time-sec")
                    .with_context(|| {
                        format!("entity {} post-trim health check", config.base.entity_id)
                    })
                    .map(|_| ()),
                Err(e) => Err(e),
            };

            match post_trim_result {
                Ok(()) => {
                    match handle.conn.get_f64("simulation/dt") {
                        Ok(dt) => {
                            let actual_hz = 1.0 / dt;
                            debug!(
                                entity_id = config.base.entity_id,
                                jsbsim_dt = format!("{dt:.6}"),
                                jsbsim_hz = format!("{actual_hz:.1}"),
                                expected_hz = SIMULATION_HZ,
                                "JSBSim dt check"
                            );
                        }
                        Err(e) => {
                            warn!(entity_id = config.base.entity_id, error = %e, "could not read simulation/dt");
                        }
                    }
                    debug!(
                        entity_id = config.base.entity_id,
                        %address,
                        attempt,
                        "JSBSim connected"
                    );
                    return Ok(handle);
                }
                Err(e) => {
                    warn!(
                        entity_id = config.base.entity_id,
                        attempt,
                        error = %e,
                        "JSBSim startup attempt failed"
                    );
                    last_error = Some(e);
                    if attempt < policy.startup_max_attempts - 1 {
                        sleep_with_cancel(
                            running,
                            policy.reconnect_wait,
                            policy.connect_cancel_poll_interval,
                            "JSBSim reconnect wait",
                        )?;
                    }
                }
            }
        }

        match last_error {
            Some(e) => Err(e.context(format!(
                "entity {}: JSBSim startup failed after {} attempts",
                config.base.entity_id, policy.startup_max_attempts
            ))),
            None => Err(anyhow!(
                "entity {}: JSBSim startup failed without an error",
                config.base.entity_id
            )),
        }
    }

    /// Start the engine, apply known-good trim values, and settle.
    ///
    /// Avoids `simulation/do_simple_trim` because the JSBSim trim solver can
    /// diverge nondeterministically and terminates the process on failure.
    /// Instead we set the C172 trim state directly (AoA ≈ 1.39°, throttle 0.70,
    /// pitch trim 0.19 — values captured from successful solver runs at
    /// 4000 ft / 90 KCAS) and iterate to let the FDM settle.
    fn run_startup(&mut self) -> Result<()> {
        // Engine start
        let start_props: &[(&str, f64)] = &[
            ("propulsion/magneto_cmd", 3.0),
            ("propulsion/starter_cmd", 1.0),
            ("fcs/throttle-cmd-norm[0]", 0.70),
            ("fcs/throttle-cmd-norm", 0.70),
            ("fcs/mixture-cmd-norm", 0.87),
        ];
        for &(name, value) in start_props {
            if let Err(e) = self.conn.set(name, value) {
                debug!(property = name, error = %e, "startup property ignored");
            }
        }
        self.maintain_fuel_reserves();

        // Spool the engine
        self.conn
            .iterate_slow(200)
            .context("startup: engine spool")?;

        // Apply known-good trim state for C172 at 4000 ft / 90 KCAS
        let trim_props: &[(&str, f64)] = &[("fcs/pitch-trim-cmd-norm", 0.19)];
        for &(name, value) in trim_props {
            if let Err(e) = self.conn.set(name, value) {
                debug!(property = name, error = %e, "trim property ignored");
            }
        }

        // Settle: let the FDM integrate with trim applied
        self.conn
            .iterate_slow(100)
            .context("startup: post-trim settle")?;

        debug!(
            entity_id = self.entity_id,
            "startup: engine started and trim applied"
        );
        Ok(())
    }

    /// Freeze fuel consumption and initialize full tank reserves on startup so
    /// long-running soak scenarios do not exhaust fuel tanks after 8.25 hours
    /// without adding per-step socket commands.
    fn maintain_fuel_reserves(&mut self) {
        for &(name, value) in FUEL_RESERVE_PROPS {
            if let Err(e) = self.conn.set(name, value) {
                debug!(property = name, error = %e, "fuel reserve property ignored");
            }
        }
    }
}

impl FdmHandle for JsbsimHandle {
    fn start(&mut self) -> Result<()> {
        debug!(entity_id = self.entity_id, "fdm.started (iterate-driven)");
        Ok(())
    }

    fn step(&mut self, dt_sec: f64) -> Result<()> {
        let total = (dt_sec * SIMULATION_HZ as f64).round() as i32;
        let total = total.max(1);

        let t_start = self.conn.get_f64("simulation/sim-time-sec")?;
        let target_time = t_start + (total as f64) / (SIMULATION_HZ as f64);

        self.conn
            .iterate(total)
            .with_context(|| format!("entity {} iterate({})", self.entity_id, total))?;

        let deadline = Instant::now() + STEP_SYNC_TIMEOUT;
        loop {
            let t_curr = self.conn.get_f64("simulation/sim-time-sec")?;
            if t_curr >= target_time - 0.0001 {
                break;
            }
            if Instant::now() > deadline {
                return Err(anyhow!(
                    "timeout waiting for JSBSim to integrate (target={}, current={})",
                    target_time,
                    t_curr
                ));
            }
            std::thread::sleep(Duration::from_millis(5));
        }

        debug!(entity_id = self.entity_id, total, "fdm.step");
        Ok(())
    }

    fn read_state(&mut self) -> Result<EntityState> {
        // Pipeline all property reads in a single batch for minimal TCP latency.
        // Order must match the index constants below.
        let props = &[
            "position/lat-geod-rad",                     // 0
            "position/long-gc-rad",                      // 1
            "position/geod-alt-ft",                      // 2  HAE
            "position/h-sl-ft",                          // 3  MSL
            "position/terrain-elevation-asl-ft",         // 4
            "velocities/v-north-fps",                    // 5
            "velocities/v-east-fps",                     // 6
            "velocities/v-down-fps",                     // 7
            "attitude/phi-rad",                          // 8  roll
            "attitude/theta-rad",                        // 9  pitch
            "attitude/psi-rad",                          // 10 yaw
            "velocities/p-rad_sec",                      // 11 roll rate
            "velocities/q-rad_sec",                      // 12 pitch rate
            "velocities/r-rad_sec",                      // 13 yaw rate
            "propulsion/engine[0]/propeller-rpm",        // 14
            "propulsion/engine[0]/egt-degF",             // 15
            "propulsion/engine[0]/cht-degF",             // 16
            "propulsion/engine[0]/oil-temperature-degF", // 17
            "propulsion/engine[0]/oil-pressure-psi",     // 18
            "propulsion/engine[0]/fuel-flow-rate-gph",   // 19
            "propulsion/engine[0]/map-inhg",             // 20
            "aero/alpha-deg",                            // 21 angle of attack
            "aero/beta-deg",                             // 22 sideslip
            "velocities/u-fps",                          // 23 body-frame forward
            "velocities/v-fps",                          // 24 body-frame right
            "velocities/w-fps",                          // 25 body-frame down
            "accelerations/a-pilot-x-ft_sec2",           // 26
            "accelerations/a-pilot-y-ft_sec2",           // 27
            "accelerations/a-pilot-z-ft_sec2",           // 28
            "aero/stall-hyst-norm",                      // 29
            "velocities/vc-kts",                         // 30 calibrated airspeed
            "fcs/elevator-pos-norm",                     // 31
            "fcs/left-aileron-pos-norm",                 // 32
            "fcs/right-aileron-pos-norm",                // 33
            "fcs/rudder-pos-norm",                       // 34
            "fcs/pitch-trim-cmd-norm",                   // 35
            "fcs/flap-pos-norm",                         // 36
            "gear/gear-pos-norm",                        // 37
        ];
        let v = self.conn.batch_get(props).context("read_state batch_get")?;

        let latitude_deg = v[0].to_degrees();
        let longitude_deg = v[1].to_degrees();
        let altitude_m = v[2] * FT_TO_M;
        let altitude_msl_m = v[3] * FT_TO_M;
        let terrain_elevation_m = v[4] * FT_TO_M;

        let state = EntityState {
            latitude_deg,
            longitude_deg,
            altitude_m,
            altitude_msl_m,
            terrain_elevation_m,
            velocity_north_mps: v[5] * FPS_TO_MPS,
            velocity_east_mps: v[6] * FPS_TO_MPS,
            velocity_down_mps: v[7] * FPS_TO_MPS,
            roll_deg: v[8].to_degrees(),
            pitch_deg: v[9].to_degrees(),
            yaw_deg: v[10].to_degrees(),
            entity_id: self.entity_id,
            site_id: self.site_id,
            application_id: self.application_id,
            force_id: self.force_id,
            entity_type: self.entity_type,
            marking: String::new(), // set by caller
            has_waypoints: false,   // overridden by caller
            roll_rate_rps: v[11],
            pitch_rate_rps: v[12],
            yaw_rate_rps: v[13],
            accel_x: 0.0, // computed by sim loop from velocity delta
            accel_y: 0.0,
            accel_z: 0.0,
            sim_time_s: 0.0, // no longer read (causes frame drift in batch)
            // Engine data from JSBSim
            engine_rpm: v[14] as f32,
            engine_egt_degf: v[15] as f32,
            engine_cht_degf: v[16] as f32,
            engine_oil_temp_degf: v[17] as f32,
            engine_oil_press_psi: v[18] as f32,
            engine_fuel_flow_gph: v[19] as f32,
            engine_mp_inhg: v[20] as f32,
            // Aero / FCS state
            alpha_deg: v[21] as f32,
            beta_deg: v[22] as f32,
            v_body_u_fps: v[23] as f32,
            v_body_v_fps: v[24] as f32,
            v_body_w_fps: v[25] as f32,
            a_x_pilot_fpss: v[26] as f32,
            a_y_pilot_fpss: v[27] as f32,
            a_z_pilot_fpss: v[28] as f32,
            stall_warning: v[29] as f32,
            vcas_kts: v[30] as f32,
            elevator_pos_norm: v[31] as f32,
            left_aileron_pos_norm: v[32] as f32,
            right_aileron_pos_norm: v[33] as f32,
            rudder_pos_norm: v[34] as f32,
            elevator_trim_norm: v[35] as f32,
            flap_pos_norm: v[36] as f32,
            gear_pos_norm: v[37] as f32,
            is_static_entity: false,
            manual_override: false,
            manual_alt_offset_m: 0.0,
            fg_aileron: 0.0,
            fg_elevator: 0.0,
            fg_rudder: 0.0,
            fg_throttle: 0.5,
            fg_elevator_trim: 0.0,
            waypoints: Vec::new(),
        };

        debug!(
            entity_id = self.entity_id,
            lat = state.latitude_deg,
            lon = state.longitude_deg,
            alt_m = state.altitude_m,
            "fdm.read_state"
        );

        Ok(state)
    }

    fn set_property(&mut self, name: &str, value: f64) -> Result<()> {
        self.conn
            .set(name, value)
            .with_context(|| format!("entity {} set '{name}'", self.entity_id))
    }

    fn set_properties(&mut self, properties: &[(&str, f64)]) -> Result<()> {
        self.conn
            .set_batch(properties)
            .with_context(|| format!("entity {} control batch", self.entity_id))
    }

    fn get_property(&mut self, name: &str) -> Result<f64> {
        self.conn
            .get_f64(name)
            .with_context(|| format!("entity {} get '{name}'", self.entity_id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use crate::config::{EntityBaseConfig, EntityTypeConfig, FlyingEntityConfig};

    #[derive(Clone, Copy)]
    enum ServerBehavior {
        /// All commands succeed normally.
        Normal,
        /// First iterate fails, rest succeed.
        SpoolFailsOnce,
        /// Complete the two startup barriers; stall the first runtime step.
        StalledSimTime,
        /// Startup iterate replies immediately, but sim time never advances.
        StalledStartupSimTime,
        /// Startup iterate replies immediately, then sim time advances after 2 polls.
        DelayedStartupSimTime,
    }

    fn spawn_fake_jsbsim_server(behavior: ServerBehavior) -> (String, Arc<AtomicUsize>) {
        let (addr, iterate_calls, _set_commands) = spawn_fake_jsbsim_server_with_sets(behavior);
        (addr, iterate_calls)
    }

    fn spawn_fake_jsbsim_server_with_sets(
        behavior: ServerBehavior,
    ) -> (String, Arc<AtomicUsize>, Arc<std::sync::Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake jsbsim listener");
        let addr = listener
            .local_addr()
            .expect("listener local addr")
            .to_string();
        let iterate_calls = Arc::new(AtomicUsize::new(0));
        let iterate_calls_thread = Arc::clone(&iterate_calls);
        let set_commands = Arc::new(std::sync::Mutex::new(Vec::new()));
        let set_commands_thread = Arc::clone(&set_commands);
        // Shared mock simulation time
        let sim_time = Arc::new(AtomicUsize::new(12_000)); // 12.000 seconds in ms
        let sim_time_thread = Arc::clone(&sim_time);

        std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            if stream.write_all(b"JSBSim>\n").is_err() {
                return;
            }
            if stream.flush().is_err() {
                return;
            }

            let Ok(reader_stream) = stream.try_clone() else {
                return;
            };
            let mut reader = BufReader::new(reader_stream);
            let mut line = String::new();
            let mut pending_advance_ms: usize = 0;
            let mut pending_polls_remaining: usize = 0;

            loop {
                line.clear();
                let Ok(read) = reader.read_line(&mut line) else {
                    break;
                };
                if read == 0 {
                    break;
                }
                let cmd = line.trim();
                if cmd.is_empty() {
                    continue;
                }

                let response = if let Some(property) = cmd.strip_prefix("get ") {
                    match property {
                        "simulation/sim-time-sec" => {
                            if pending_advance_ms > 0 {
                                if pending_polls_remaining > 0 {
                                    pending_polls_remaining -= 1;
                                } else {
                                    sim_time_thread.fetch_add(pending_advance_ms, Ordering::SeqCst);
                                    pending_advance_ms = 0;
                                }
                            }
                            let ms = sim_time_thread.load(Ordering::SeqCst);
                            #[allow(clippy::cast_precision_loss)]
                            let sec = ms as f64 / 1000.0;
                            format!("simulation/sim-time-sec = {sec}\n")
                        }
                        "simulation/dt" => "simulation/dt = 0.0025\n".to_string(),
                        _ => format!("{property} = 0.0\n"),
                    }
                } else if cmd.starts_with("iterate ") {
                    let frames: usize = cmd
                        .strip_prefix("iterate ")
                        .unwrap_or("0")
                        .parse()
                        .unwrap_or(0);

                    let call = iterate_calls_thread.fetch_add(1, Ordering::SeqCst);
                    match behavior {
                        ServerBehavior::SpoolFailsOnce if call == 0 => {
                            "iterate failed\n".to_string()
                        }
                        ServerBehavior::StalledSimTime if call >= 2 => {
                            // Complete the two startup barriers; stall the first runtime step.
                            format!("{frames} Iterations performed\n")
                        }
                        ServerBehavior::StalledStartupSimTime => {
                            format!("{frames} Iterations performed\n")
                        }
                        ServerBehavior::DelayedStartupSimTime if call < 2 => {
                            pending_advance_ms = (frames * 5) / 2;
                            pending_polls_remaining = 2;
                            format!("{frames} Iterations performed\n")
                        }
                        _ => {
                            // Advance simulation time by 2.5ms per frame (400hz)
                            let added_ms = (frames * 5) / 2;
                            sim_time_thread.fetch_add(added_ms, Ordering::SeqCst);

                            format!("{frames} Iterations performed\n")
                        }
                    }
                } else if cmd.starts_with("set ") {
                    if let Ok(mut recorded) = set_commands_thread.lock() {
                        recorded.push(format!(
                            "{cmd} @sim_ms={}",
                            sim_time_thread.load(Ordering::SeqCst)
                        ));
                    }
                    "ok set successful\n".to_string()
                } else {
                    "unknown command\n".to_string()
                };

                if stream.write_all(response.as_bytes()).is_err() {
                    break;
                }
                if stream.flush().is_err() {
                    break;
                }
            }
        });

        (addr, iterate_calls, set_commands)
    }

    fn test_policy(startup_max_attempts: usize) -> StartupPolicy {
        StartupPolicy {
            startup_max_attempts,
            connect_retry_window: Duration::from_millis(150),
            connect_retry_interval: Duration::from_millis(40),
            connect_cancel_poll_interval: Duration::from_millis(10),
            reconnect_wait: Duration::from_millis(5),
        }
    }

    fn remote_flying_config(address: String) -> FlyingEntityConfig {
        FlyingEntityConfig {
            base: EntityBaseConfig {
                entity_id: 42,
                site_id: 1,
                application_id: 1,
                force_id: 1,
                name: "test-flying".to_string(),
                entity_type: EntityTypeConfig::default(),
            },
            aircraft: "c172x".to_string(),
            jsbsim: JsbsimConnectionMode::Remote { address },
            flight_plan: None,
        }
    }

    // Withhold replies until all three `set` lines arrive so `set_batch` must pipeline writes.
    fn exercise_control_batch(response: &'static [u8], expect_ok: bool) {
        use std::net::Shutdown;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind batch test listener");
        let addr = listener.local_addr().expect("batch listener local addr");
        let peer = std::thread::spawn(move || {
            let (mut wire, _) = listener.accept().expect("accept batch client");
            wire.set_read_timeout(Some(Duration::from_secs(2)))
                .expect("set peer read timeout");
            let mut reader = BufReader::new(wire.try_clone().expect("clone peer socket"));
            for expected in ["set a 1\n", "set b 2\n", "set c 3\n"] {
                let mut s = String::new();
                reader.read_line(&mut s).expect("read batched set command");
                assert_eq!(s, expected);
            }
            wire.write_all(response).expect("write batch response");
            if expect_ok {
                let mut after = String::new();
                reader.read_line(&mut after).expect("read post-batch line");
                assert_eq!(after, "iterate 80\n");
                wire.write_all(b"Iterations performed\r\n")
                    .expect("write iterate ack");
            } else {
                wire.shutdown(Shutdown::Write)
                    .expect("shutdown peer write half");
            }
        });
        let wire = TcpStream::connect(addr).expect("connect batch client");
        wire.set_read_timeout(Some(Duration::from_secs(2)))
            .expect("set client read timeout");
        let mut conn = JsbsimConnection {
            reader: BufReader::new(wire.try_clone().expect("clone client socket")),
            writer: wire,
            line_buf: String::new(),
        };
        let result = conn.set_batch(&[("a", 1.0), ("b", 2.0), ("c", 3.0)]);
        assert_eq!(result.is_ok(), expect_ok);
        if result.is_ok() {
            conn.set_batch(&[]).expect("empty batch must be a no-op");
            conn.iterate(80).expect("iterate after valid batch");
        }
        drop(conn);
        peer.join().expect("peer thread panicked");
    }

    #[test]
    fn set_batch_enforces_order_complete_acks_and_empty_noop() {
        exercise_control_batch(
            b"set successful\r\nJSBSim> set successful\r\nJSBSim> set successful\r\nJSBSim> ",
            true,
        );
        exercise_control_batch(
            b"set successful\r\nJSBSim> Unknown property\r\nJSBSim> set successful\r\n",
            false,
        );
        exercise_control_batch(b"set successful\r\nset successful\r\n", false);
    }

    #[test]
    fn startup_waits_for_spool_sim_time_before_applying_trim() {
        let (address, iterate_calls, set_commands) =
            spawn_fake_jsbsim_server_with_sets(ServerBehavior::DelayedStartupSimTime);
        let config = remote_flying_config(address);
        let running = AtomicBool::new(true);

        let mut handle = JsbsimHandle::new_with_policy(&config, &running, &test_policy(1))
            .expect("startup with delayed sim-time advance should succeed");

        assert_eq!(iterate_calls.load(Ordering::SeqCst), 2);
        let sim_time_after_startup = handle
            .get_property("simulation/sim-time-sec")
            .expect("read post-startup sim-time");
        // Initial 12.0s + 200 frames (0.5s) + 100 frames (0.25s) = 12.75s
        assert!(
            (sim_time_after_startup - 12.75).abs() < 1e-6,
            "expected sim-time 12.75s after startup barriers, got {sim_time_after_startup}"
        );

        let commands = set_commands
            .lock()
            .expect("set_commands lock should not poison");
        let trim_cmd = commands
            .iter()
            .find(|cmd| cmd.starts_with("set fcs/pitch-trim-cmd-norm 0.19"))
            .expect("trim property must be sent during startup");
        assert_eq!(
            trim_cmd, "set fcs/pitch-trim-cmd-norm 0.19 @sim_ms=12500",
            "trim must be applied only after spool barrier reaches 12.5s"
        );
    }

    #[test]
    fn startup_fails_when_spool_sim_time_stalls() {
        let (address, _iterate_calls) =
            spawn_fake_jsbsim_server(ServerBehavior::StalledStartupSimTime);
        let config = remote_flying_config(address);
        let running = AtomicBool::new(true);

        let Err(err) = JsbsimHandle::new_with_policy(&config, &running, &test_policy(1)) else {
            panic!("stalled startup iterate must fail");
        };
        let chain = format!("{err:#}");
        assert!(
            chain.contains("timeout waiting for JSBSim startup iterate(200)"),
            "expected startup iterate timeout error, got: {chain}"
        );
    }

    #[test]
    fn startup_succeeds_with_normal_server() {
        let (address, iterate_calls) = spawn_fake_jsbsim_server(ServerBehavior::Normal);
        let config = remote_flying_config(address);
        let running = AtomicBool::new(true);

        let handle = JsbsimHandle::new_with_policy(&config, &running, &test_policy(1))
            .expect("startup with normal server should succeed");

        // Engine spool (iterate 200) + settle (iterate 100)
        assert!(
            iterate_calls.load(Ordering::SeqCst) >= 2,
            "startup must call iterate for spool and settle, got {}",
            iterate_calls.load(Ordering::SeqCst),
        );
        assert_eq!(handle.entity_id, 42);
    }

    #[test]
    fn startup_fails_when_spool_fails_and_retries_exhausted() {
        let (address, _iterate_calls) = spawn_fake_jsbsim_server(ServerBehavior::SpoolFailsOnce);
        let config = remote_flying_config(address);
        let running = AtomicBool::new(true);

        // With 1 outer attempt, a spool failure should propagate.
        let result = JsbsimHandle::new_with_policy(&config, &running, &test_policy(1));
        let Err(err) = result else {
            panic!("spool failure must be surfaced as startup error");
        };

        let msg = err.to_string();
        assert!(
            msg.contains("startup failed") || msg.contains("engine spool"),
            "expected startup failure, got: {msg}"
        );
    }

    #[test]
    fn connect_retries_stop_when_cancelled() {
        let running = Arc::new(AtomicBool::new(true));
        let running_for_cancel = Arc::clone(&running);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            running_for_cancel.store(false, Ordering::SeqCst);
        });

        let result = JsbsimConnection::connect_with_policy(
            "127.0.0.1:9",
            running.as_ref(),
            &StartupPolicy {
                startup_max_attempts: 1,
                connect_retry_window: Duration::from_secs(1),
                connect_retry_interval: Duration::from_millis(250),
                connect_cancel_poll_interval: Duration::from_millis(10),
                reconnect_wait: Duration::from_millis(1),
            },
        );

        let Err(err) = result else {
            panic!("connect should stop when cancelled");
        };

        assert!(
            err.to_string().contains("cancelled"),
            "expected cancellation error, got: {err}"
        );
    }

    #[test]
    fn parse_get_response_accepts_matching_property_name() {
        let value = JsbsimConnection::parse_get_response(
            "position/lat-geod-rad",
            "position/lat-geod-rad = 0.611",
        )
        .expect("matching property should parse");

        assert!((value - 0.611).abs() < 1e-12);
    }

    #[test]
    fn parse_get_response_rejects_property_name_mismatch() {
        let err = JsbsimConnection::parse_get_response(
            "position/lat-geod-rad",
            "position/geod-alt-ft = 5000.0",
        )
        .expect_err("mismatched property must fail");

        let msg = err.to_string();
        assert!(
            msg.contains("property mismatch") && msg.contains("position/geod-alt-ft"),
            "unexpected mismatch error: {msg}"
        );
    }

    #[test]
    fn parse_get_response_accepts_prompt_prefixed_property_name() {
        let value = JsbsimConnection::parse_get_response(
            "simulation/sim-time-sec",
            "JSBSim> simulation/sim-time-sec = 1.50249999999998",
        )
        .expect("prompt-prefixed property should parse");

        assert!((value - 1.502_499_999_999_98).abs() < 1e-12);
    }

    #[test]
    fn tcp_timeout_is_two_seconds() {
        assert_eq!(TCP_TIMEOUT, Duration::from_secs(2));
    }

    #[test]
    fn iterate_timeout_exceeds_tcp_timeout() {
        assert!(ITERATE_TIMEOUT > TCP_TIMEOUT);
    }

    #[test]
    fn step_succeeds_when_time_advances() {
        let (address, _iterate_calls) = spawn_fake_jsbsim_server(ServerBehavior::Normal);
        let config = remote_flying_config(address);
        let running = AtomicBool::new(true);

        let mut handle = JsbsimHandle::new_with_policy(&config, &running, &test_policy(1))
            .expect("startup should succeed");

        handle.step(0.2).expect("step should complete successfully");
    }

    #[test]
    fn step_fails_with_timeout_when_time_stalls() {
        let (address, _iterate_calls) = spawn_fake_jsbsim_server(ServerBehavior::StalledSimTime);
        let config = remote_flying_config(address);
        let running = AtomicBool::new(true);

        let mut handle = JsbsimHandle::new_with_policy(&config, &running, &test_policy(1))
            .expect("startup should succeed");

        let err = handle
            .step(0.2)
            .expect_err("step should timeout when sim time stalls");
        let msg = err.to_string();
        assert!(
            msg.contains("timeout waiting for JSBSim"),
            "expected timeout error, got: {msg}"
        );
    }

    #[test]
    fn startup_freezes_fuel_consumption_without_per_step_commands() {
        let (address, _iterate_calls, set_commands) =
            spawn_fake_jsbsim_server_with_sets(ServerBehavior::Normal);
        let config = remote_flying_config(address);
        let running = AtomicBool::new(true);

        let mut handle = JsbsimHandle::new_with_policy(&config, &running, &test_policy(1))
            .expect("startup should succeed");

        handle.step(0.1).expect("first step should succeed");
        handle.step(0.1).expect("second step should succeed");

        let commands = set_commands
            .lock()
            .expect("set_commands lock should not poison");
        for expected in [
            "set propulsion/fuel_freeze 1",
            "set propulsion/tank[0]/contents-lbs 130",
            "set propulsion/tank[1]/contents-lbs 130",
        ] {
            let count = commands
                .iter()
                .filter(|cmd| cmd.split(" @sim_ms=").next() == Some(expected))
                .count();
            assert_eq!(
                count, 1,
                "expected '{expected}' once during startup without per-step repeats (count={count}), got {commands:?}"
            );
        }
    }
}
