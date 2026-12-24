//! The questions the desktop asks a server, each one command plus a parser.

use crate::parse::{
    self, Address, Disk, Login, Package, Process, Sample, Service, SystemInfo, Upgrade,
};
use crate::quote::{is_unit_name, sh_quote};
use crate::ssh::Session;

/// A connected server and what we know about it.
#[derive(Clone)]
pub struct Server {
    pub session: Session,
    pub info: SystemInfo,
    pub home: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceAction {
    Start,
    Stop,
    Restart,
    Enable,
    Disable,
}

impl ServiceAction {
    pub fn verb(self) -> &'static str {
        match self {
            ServiceAction::Start => "start",
            ServiceAction::Stop => "stop",
            ServiceAction::Restart => "restart",
            ServiceAction::Enable => "enable",
            ServiceAction::Disable => "disable",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Power {
    Restart,
    ShutDown,
}

impl Server {
    /// Reads the basics right after signing in.
    pub async fn open(session: Session) -> anyhow::Result<Server> {
        let info = parse::system_info(&session.exec(parse::SYSTEM_COMMAND).await?.stdout);
        let home = session.home().await.unwrap_or_else(|_| "/".into());
        Ok(Server {
            session,
            info,
            home,
        })
    }

    pub fn is_root(&self) -> bool {
        self.info.is_root
    }

    pub async fn sample(&self) -> anyhow::Result<Sample> {
        Ok(parse::sample(
            &self.session.exec(parse::SAMPLE_COMMAND).await?.stdout,
        ))
    }

    pub async fn processes(&self) -> anyhow::Result<Vec<Process>> {
        Ok(parse::processes(
            &self.session.exec(parse::PS_COMMAND).await?.into_result()?,
        ))
    }

    /// Ends a process: `force` sends KILL instead of TERM.
    pub async fn end_process(&self, pid: u32, force: bool) -> anyhow::Result<()> {
        if pid <= 1 {
            anyhow::bail!("Process {pid} keeps the server running, so Fenestra won't end it.");
        }
        let sig = if force { "KILL" } else { "TERM" };
        let cmd = format!("kill -s {sig} {pid}");
        let out = self.session.exec(&cmd).await?;
        if out.ok() {
            return Ok(());
        }
        if !self.is_root() && out.stderr.contains("Operation not permitted") {
            self.session
                .exec_admin(&cmd, false)
                .await?
                .into_result()
                .map_err(sudo_hint)?;
            return Ok(());
        }
        out.into_result()?;
        Ok(())
    }

    pub async fn services(&self) -> anyhow::Result<Vec<Service>> {
        Ok(parse::services(
            &self.session.exec(parse::SERVICES_COMMAND).await?.stdout,
        ))
    }

    pub async fn service_action(&self, unit: &str, action: ServiceAction) -> anyhow::Result<()> {
        if !is_unit_name(unit) {
            anyhow::bail!("{unit} isn't a service name Fenestra understands.");
        }
        let cmd = format!("systemctl {} {}", action.verb(), sh_quote(unit));
        self.session
            .exec_admin(&cmd, self.is_root())
            .await?
            .into_result()
            .map_err(sudo_hint)?;
        Ok(())
    }

    /// The last lines of a service's log.
    pub async fn service_log(&self, unit: &str, lines: u32) -> anyhow::Result<String> {
        if !is_unit_name(unit) {
            anyhow::bail!("{unit} isn't a service name Fenestra understands.");
        }
        let cmd = format!(
            "journalctl -u {} -n {} --no-pager -o short-iso 2>&1",
            sh_quote(unit),
            lines.min(2000)
        );
        match self.session.exec_admin(&cmd, self.is_root()).await {
            Ok(out) => Ok(out.stdout),
            Err(e) if e.is::<crate::ssh::SudoPasswordNeeded>() => {
                Ok(self.session.exec(&cmd).await?.stdout)
            }
            Err(e) => Err(e),
        }
    }

    pub async fn disks(&self) -> anyhow::Result<Vec<Disk>> {
        Ok(parse::disks(
            &self.session.exec(parse::DISKS_COMMAND).await?.stdout,
        ))
    }

    pub async fn addresses(&self) -> anyhow::Result<Vec<Address>> {
        Ok(parse::addresses(
            &self.session.exec(parse::ADDRESSES_COMMAND).await?.stdout,
        ))
    }

    pub async fn upgrades(&self) -> anyhow::Result<Vec<Upgrade>> {
        Ok(parse::upgrades(
            &self.session.exec(parse::UPGRADES_COMMAND).await?.stdout,
        ))
    }

    pub async fn packages(&self) -> anyhow::Result<Vec<Package>> {
        Ok(parse::packages(
            &self.session.exec(parse::PACKAGES_COMMAND).await?.stdout,
        ))
    }

    /// Refreshes the package lists (`apt-get update`), which needs admin rights.
    pub async fn refresh_package_lists(&self) -> anyhow::Result<()> {
        self.session
            .exec_admin(
                "DEBIAN_FRONTEND=noninteractive apt-get update -q",
                self.is_root(),
            )
            .await?
            .into_result()
            .map_err(sudo_hint)?;
        Ok(())
    }

    /// The server's clock, as the server reads it.
    /// Installs every available update (needs admin rights).
    pub async fn upgrade_all(&self) -> anyhow::Result<()> {
        let cmd = "export DEBIAN_FRONTEND=noninteractive; apt-get upgrade -y -q -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold";
        self.session
            .exec_admin(cmd, self.is_root())
            .await?
            .into_result()
            .map_err(sudo_hint)?;
        Ok(())
    }

    pub async fn clock(&self) -> anyhow::Result<String> {
        Ok(self
            .session
            .exec("date '+%A, %B %-d, %Y %H:%M:%S %Z'")
            .await?
            .stdout
            .trim()
            .to_string())
    }

    pub async fn logins(&self) -> anyhow::Result<Vec<Login>> {
        Ok(parse::logins(
            &self.session.exec(parse::LOGINS_COMMAND).await?.stdout,
        ))
    }

    pub async fn set_hostname(&self, name: &str) -> anyhow::Result<()> {
        if name.is_empty()
            || name.len() > 63
            || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            anyhow::bail!("A server name can use letters, numbers and dashes, up to 63 of them.");
        }
        let cmd = format!("hostnamectl set-hostname {}", sh_quote(name));
        self.session
            .exec_admin(&cmd, self.is_root())
            .await?
            .into_result()
            .map_err(sudo_hint)?;
        Ok(())
    }

    pub async fn power(&self, what: Power) -> anyhow::Result<()> {
        let cmd = match what {
            Power::Restart => "systemctl reboot",
            Power::ShutDown => "systemctl poweroff",
        };
        // The connection drops as the server goes down, so a failed read is fine.
        let out = self.session.exec_admin(cmd, self.is_root()).await;
        if let Ok(out) = out {
            if !out.ok() && !out.stderr.is_empty() {
                return Err(sudo_hint(anyhow::anyhow!(out.stderr.trim().to_string())));
            }
        }
        Ok(())
    }
}

fn sudo_hint(e: anyhow::Error) -> anyhow::Error {
    let s = e.to_string();
    if s.contains("not in the sudoers") || s.contains("may not run sudo") {
        anyhow::anyhow!("This account isn't allowed to use sudo on this server, so it can't make admin changes. Sign in as an admin user or as root.")
    } else {
        e
    }
}
