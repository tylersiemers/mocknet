//! Load-test client: opens many SSH sessions to a MockNet server and measures
//! logins, memory use and response times.

mod api;
mod client;
mod server;
mod stats;

use std::collections::{BTreeMap, HashSet};
use std::error::Error;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use clap::Parser;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tokio::time::Instant;

use client::{Client, ClientError, Login};
use server::Running;
use stats::Times;

/// Measures a MockNet server under load.
#[derive(Debug, Clone, Parser)]
struct Args {
    /// Start this server and measure its startup; otherwise one must be running.
    #[arg(long, requires = "config")]
    server: Option<PathBuf>,
    /// Configuration file for `--server`.
    #[arg(long, requires = "server")]
    config: Option<PathBuf>,
    /// Process to read memory use from when the server is already running.
    #[arg(long, conflicts_with = "server")]
    pid: Option<u32>,

    /// Address of the server's API. The devices are then created through it
    /// instead of being expected to exist, and the time this takes is measured.
    #[arg(long, value_name = "API")]
    create: Option<SocketAddr>,

    #[arg(long, default_value = "127.0.0.1")]
    host: IpAddr,
    #[arg(long, default_value_t = 20000)]
    first_port: u16,
    /// The first device's address in IP mode, where `--first-port` is the port of
    /// every device.
    #[arg(long, conflicts_with = "host")]
    first_address: Option<Ipv4Addr>,
    /// Devices to connect to, on consecutive ports or addresses.
    #[arg(long, default_value_t = 10_000, value_parser = clap::value_parser!(u16).range(1..))]
    devices: u16,
    /// Sessions to open, spread evenly over the devices.
    #[arg(long, default_value_t = 10_000)]
    sessions: usize,
    /// Logins to attempt at once. By default all of them, as a connection storm.
    #[arg(long)]
    concurrent_logins: Option<usize>,

    #[arg(long, default_value = "admin")]
    username: String,
    #[arg(long, default_value = "mocknet")]
    password: String,
    /// May be repeated. Each session uses the one its device answers at most length.
    #[arg(long = "command", default_values = ["show version", "display system"])]
    commands: Vec<String>,

    /// Seconds to leave all sessions idle before memory use is read.
    #[arg(long, default_value_t = 10)]
    idle: u64,
    /// Sessions that send commands while the rest stay idle.
    #[arg(long, default_value_t = 5_000)]
    active: usize,
    /// Milliseconds between two commands of one active session.
    #[arg(long, default_value_t = 1_000, value_parser = clap::value_parser!(u64).range(1..))]
    interval: u64,
    /// Seconds to send commands for.
    #[arg(long, default_value_t = 30)]
    duration: u64,
    /// Seconds to wait for a login or an answer.
    #[arg(long, default_value_t = 60)]
    timeout: u64,
}

impl Args {
    fn address(&self, session: usize) -> SocketAddr {
        // The remainder is less than `devices`, so it fits.
        let device = (session % usize::from(self.devices)) as u16;
        match self.first_address {
            Some(first) => {
                let address = Ipv4Addr::from_bits(first.to_bits() + u32::from(device));
                SocketAddr::new(address.into(), self.first_port)
            }
            None => SocketAddr::new(self.host, self.first_port + device),
        }
    }

    fn login(&self) -> Login {
        Login {
            username: self.username.clone(),
            password: self.password.clone(),
            timeout: Duration::from_secs(self.timeout),
        }
    }
}

/// Failures by message, so that thousands of equal ones take one line.
#[derive(Debug, Default)]
struct Failures(BTreeMap<String, usize>);

impl Failures {
    fn add(&mut self, error: &ClientError) {
        *self.0.entry(error.to_string()).or_default() += 1;
    }

    fn count(&self) -> usize {
        self.0.values().sum()
    }

    fn print(&self) {
        for (message, count) in &self.0 {
            println!("  {count} x {message}");
        }
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    match run(Args::parse()).await {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Returns whether every login and command succeeded.
async fn run(args: Args) -> Result<bool, Box<dyn Error>> {
    if args.first_address.is_none() && u32::from(args.first_port) + u32::from(args.devices) > 65_536
    {
        return Err("the devices run past port 65535".into());
    }
    let limit = rlimit::increase_nofile_limit(u64::MAX)?;
    if limit < args.sessions as u64 + 64 {
        return Err(format!(
            "the open file limit is {limit}, too low for {} sessions; raise it with `ulimit -n`",
            args.sessions
        )
        .into());
    }
    // `Config` cannot be built with a struct literal outside its crate.
    let mut config = russh::client::Config::default();
    config.nodelay = true;
    let config = Arc::new(config);

    let mut running = None;
    if let (Some(program), Some(file)) = (&args.server, &args.config) {
        let start = Instant::now();
        let server = running.insert(Running::start(program, file)?);
        if let Some(api) = args.create {
            wait_for_api(&args, api, server).await?;
        } else {
            wait_until_ready(&args, &config, server).await?;
            println!(
                "startup: {:.2?} until the last device let us log in",
                start.elapsed()
            );
        }
    }
    if let Some(api) = args.create {
        let start = Instant::now();
        let (username, password) = (&args.username, &args.password);
        let first_port = args.first_address.is_none().then_some(args.first_port);
        api::create_devices(api, args.devices, first_port, username, password).await?;
        let created = start.elapsed();
        let last = args.address(usize::from(args.devices) - 1);
        Client::connect(Arc::clone(&config), last, &args.login()).await?;
        println!(
            "creating {} devices through the API: {created:.2?}, {:.2?} until the last let us log in",
            args.devices,
            start.elapsed()
        );
    }
    let pid = running.as_ref().map(Running::id).or(args.pid);
    let print_memory = |when: &str| {
        if let Some(memory) = pid.and_then(server::memory) {
            println!("server memory, {when}: {memory} MiB");
        }
    };
    print_memory("no sessions");

    let (clients, mut failures) = log_in(&args, &config).await;
    print_memory("all sessions open");
    tokio::time::sleep(Duration::from_secs(args.idle)).await;
    print_memory("all sessions idle");

    let clients = check(&args, clients, &mut failures).await;
    if args.active > 0 && args.duration > 0 {
        load(&args, clients, &mut failures).await;
        print_memory("after the load");
    }
    println!("failures: {}", failures.count());
    failures.print();
    Ok(failures.count() == 0)
}

async fn wait_for_api(
    args: &Args,
    api: SocketAddr,
    server: &mut Running,
) -> Result<(), Box<dyn Error>> {
    let deadline = Instant::now() + Duration::from_secs(args.timeout);
    while let Err(e) = tokio::net::TcpStream::connect(api).await {
        if server.has_exited() {
            return Err("the server exited during startup".into());
        }
        if Instant::now() > deadline {
            return Err(format!("the API did not get ready: {e}").into());
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    Ok(())
}

async fn wait_until_ready(
    args: &Args,
    config: &Arc<russh::client::Config>,
    server: &mut Running,
) -> Result<(), Box<dyn Error>> {
    let deadline = Instant::now() + Duration::from_secs(args.timeout);
    let last = args.address(usize::from(args.devices) - 1);
    loop {
        let error = match Client::connect(Arc::clone(config), last, &args.login()).await {
            Ok(_) => return Ok(()),
            Err(e) => e,
        };
        if server.has_exited() {
            return Err("the server exited during startup".into());
        }
        if Instant::now() > deadline {
            return Err(format!("the server did not get ready: {error}").into());
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

async fn log_in(args: &Args, config: &Arc<russh::client::Config>) -> (Vec<Client>, Failures) {
    let at_once = args.concurrent_logins.unwrap_or(args.sessions);
    let slots = Arc::new(Semaphore::new(at_once.max(1)));
    let start = Instant::now();
    let mut tasks = JoinSet::new();
    for session in 0..args.sessions {
        let (slots, config) = (Arc::clone(&slots), Arc::clone(config));
        let (address, login) = (args.address(session), args.login());
        tasks.spawn(async move {
            let _slot = slots.acquire().await;
            let start = Instant::now();
            let client = Client::connect(config, address, &login).await?;
            Ok((client, start.elapsed()))
        });
    }

    let (mut clients, mut times) = (Vec::new(), Vec::new());
    let mut failures = Failures::default();
    while let Some(result) = tasks.join_next().await {
        match result {
            Ok(Ok((client, time))) => {
                clients.push(client);
                times.push(time);
            }
            Ok(Err(e)) => failures.add(&e),
            Err(e) => eprintln!("a login task failed: {e}"),
        }
    }
    let elapsed = start.elapsed();
    let rate = clients.len() as f64 / elapsed.as_secs_f64();
    println!(
        "logins: {} of {} succeeded in {elapsed:.1?}, {rate:.0} per second, {at_once} at once",
        clients.len(),
        args.sessions,
    );
    println!("  login time: {}", Times::new(times));
    let prompts: HashSet<_> = clients.iter().map(|client| &client.prompt).collect();
    let keys: HashSet<_> = clients.iter().map(|client| &client.host_key).collect();
    println!(
        "  distinct devices seen: {} by prompt, {} by host key",
        prompts.len(),
        keys.len()
    );
    (clients, failures)
}

/// Tries every command on every session, which proves that none was dropped
/// while idle, and picks the command each session will use.
async fn check(
    args: &Args,
    clients: Vec<Client>,
    failures: &mut Failures,
) -> Vec<(Client, String)> {
    let opened = clients.len();
    let slots = Arc::new(Semaphore::new(256));
    let mut tasks = JoinSet::new();
    for mut client in clients {
        let (slots, commands) = (Arc::clone(&slots), args.commands.clone());
        tasks.spawn(async move {
            let _slot = slots.acquire().await;
            let mut best = (0, String::new());
            for command in commands {
                let size = client.run(&command).await?;
                if size > best.0 {
                    best = (size, command);
                }
            }
            Ok((client, best.1))
        });
    }
    let mut alive = Vec::new();
    while let Some(result) = tasks.join_next().await {
        match result {
            Ok(Ok(client)) => alive.push(client),
            Ok(Err(e)) => failures.add(&e),
            Err(e) => eprintln!("a session task failed: {e}"),
        }
    }
    println!(
        "sessions still answering after the idle time: {} of {opened}",
        alive.len()
    );
    alive
}

async fn load(args: &Args, clients: Vec<(Client, String)>, failures: &mut Failures) {
    let interval = Duration::from_millis(args.interval);
    let duration = Duration::from_secs(args.duration);
    let active = args.active.min(clients.len());
    let start = Instant::now() + Duration::from_millis(100);
    let end = start + duration;

    let mut clients = clients.into_iter();
    let mut tasks = JoinSet::new();
    for (i, (mut client, command)) in clients.by_ref().take(active).enumerate() {
        // Spread evenly, so that commands arrive at a steady rate.
        let first = start + interval.mul_f64(i as f64 / active as f64);
        tasks.spawn(async move {
            let mut times = Vec::new();
            let mut due = first;
            while due < end {
                tokio::time::sleep_until(due).await;
                // Timed from when the command was due, not from when it was
                // sent, so that a stall is not hidden by commands held back.
                match client.run(&command).await {
                    Ok(_) => times.push(due.elapsed()),
                    Err(e) => return (client, times, Some(e)),
                }
                due += interval;
            }
            (client, times, None)
        });
    }
    // Keep the other sessions open meanwhile.
    let idle: Vec<_> = clients.collect();

    let mut times = Vec::new();
    let mut finished = Vec::new();
    while let Some(result) = tasks.join_next().await {
        match result {
            Ok((client, new, error)) => {
                finished.push(client);
                times.extend(new);
                if let Some(e) = error {
                    failures.add(&e);
                }
            }
            Err(e) => eprintln!("a session task failed: {e}"),
        }
    }
    let times = Times::new(times);
    println!(
        "commands: {} from {active} active sessions, {} idle, {:.0} per second",
        times.len(),
        idle.len(),
        times.len() as f64 / duration.as_secs_f64()
    );
    println!("  response time: {times}");
}
