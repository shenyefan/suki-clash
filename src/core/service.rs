use super::{Phase, Snapshot, launch::Launch};
use crate::storage::AppPaths;
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use tokio::{process::Child, sync::watch};

#[derive(Clone)]
pub(crate) enum Command {
    ToggleSystemProxy,
    Gist(super::gist::Command),
    LocalBackup(super::local_backup::Command),
    Diagnostics(std::path::PathBuf),
    AppUpdate(super::app_update::Command),
    ProxyPreferences {
        profile: Option<u64>,
        change: crate::proxies::preferences::Change,
    },
    WindowsNetwork(suki_service::windows_network::Request),
    ToggleTun,
    PlatformService(super::privileged::Action),
    Profiles(super::ProfileCommand),
    Overrides(super::OverrideChange),
    ScriptLogs(u64),
    CheckDocument {
        kind: crate::profiles::model::DocumentKind,
        content: String,
    },
    Start,
    Stop,
    PrepareExit(async_channel::Sender<Result<(), String>>),
    Restart,
    Activate(u64),
    Settings {
        kind: crate::preferences::SettingsKind,
        patch: crate::storage::Values,
    },
    Tunnel(crate::configuration::tunnels::Change),
    Interfaces,
    ProxyNames,
    Proxy(crate::proxies::runtime::Action),
    Connections(crate::traffic::ConnectionAction),
    Chain(crate::proxies::chain_config::Change),
    Validate,
    FlushFakeIp,
    RuntimeConfig,
    ChainCandidates,
    UpdateGeo,
    UpdateDatabase(crate::configuration::resources::Database),
    Resources,
    Rules,
    UpdateProviders {
        kind: super::ProviderKind,
        name: Option<String>,
        generation: u64,
    },
    CheckUpdate(super::ReleaseSelection),
    Install(super::ReleaseSelection),
    Versions {
        refresh: bool,
    },
}
impl Command {
    pub(crate) fn operation(&self) -> &'static str {
        use crate::proxies::runtime::Action;
        match self {
            Self::ToggleSystemProxy => "切换系统代理",
            Self::ToggleTun => "切换虚拟网卡",
            Self::WindowsNetwork(suki_service::windows_network::Request::List) => "读取 UWP 应用",
            Self::WindowsNetwork(suki_service::windows_network::Request::SetLoopback {
                ..
            }) => "设置 UWP 回环豁免",
            Self::WindowsNetwork(suki_service::windows_network::Request::RebuildFirewall) => {
                "重建防火墙规则"
            }
            Self::PlatformService(super::privileged::Action::Install) => "安装服务",
            Self::PlatformService(super::privileged::Action::Update) => "更新服务",
            Self::PlatformService(super::privileged::Action::Repair) => "修复服务",
            Self::PlatformService(super::privileged::Action::Uninstall) => "卸载服务",
            Self::Gist(_) => "Gist 备份操作",
            Self::LocalBackup(_) => "本地备份操作",
            Self::Diagnostics(_) => "导出诊断信息",
            Self::AppUpdate(_) => "应用更新操作",
            Self::ProxyPreferences { .. } => "保存代理偏好",
            Self::Profiles(super::ProfileCommand::Save { .. }) => "保存订阅",
            Self::Profiles(super::ProfileCommand::Update { .. }) => "更新订阅",
            Self::Profiles(super::ProfileCommand::Enhance { .. }) => "应用订阅增强",
            Self::Profiles(super::ProfileCommand::Restore { .. }) => "恢复订阅",
            Self::Overrides(_) => "覆写操作",
            Self::ScriptLogs(_) => "读取脚本日志",
            Self::CheckDocument { .. } => "校验文档",
            Self::Start => "启动内核",
            Self::Stop => "停止内核",
            Self::PrepareExit(_) => "准备退出",
            Self::Restart => "重启内核",
            Self::Activate(_) => "激活订阅",
            Self::Settings { .. } => "保存设置",
            Self::Tunnel(_) => "修改隧道",
            Self::Interfaces => "读取网卡",
            Self::ProxyNames => "读取代理名称",
            Self::Proxy(Action::Refresh) => "刷新代理",
            Self::Proxy(Action::Mode(_)) => "切换出站模式",
            Self::Proxy(Action::Select { .. }) => "选择节点",
            Self::Proxy(Action::Unfix { .. }) => "取消固定节点",
            Self::Connections(_) => "关闭连接",
            Self::Chain(_) => "修改代理链",
            Self::Validate => "校验配置",
            Self::FlushFakeIp => "清空 Fake-IP 缓存",
            Self::RuntimeConfig => "读取运行配置",
            Self::ChainCandidates => "读取代理链候选",
            Self::UpdateGeo => "更新 GeoData",
            Self::UpdateDatabase(_) => "更新数据库",
            Self::Resources => "读取外部资源",
            Self::Rules => "读取规则",
            Self::UpdateProviders { .. } => "更新集合",
            Self::CheckUpdate(_) => "检查内核更新",
            Self::Install(_) => "安装内核",
            Self::Versions { .. } => "读取内核版本",
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ServiceError {
    #[error("已有内核操作正在执行，请等待完成")]
    Busy,
    #[error("内核执行端已停止")]
    Closed,
    #[error("内核请求编号已耗尽")]
    RequestIdExhausted,
}

struct Reservation(Arc<AtomicBool>);
impl Drop for Reservation {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}
struct Request {
    id: u64,
    command: Command,
    _reservation: Reservation,
}

pub(crate) struct Service {
    tests: async_channel::Sender<super::delays::Request>,
    sender: async_channel::Sender<Request>,
    events: async_channel::Receiver<Snapshot>,
    shutdown: watch::Sender<bool>,
    busy: Arc<AtomicBool>,
    next_id: u64,
    worker: Option<JoinHandle<Result<(), String>>>,
    runtime_events: async_channel::Receiver<Arc<super::Runtime>>,
    probe_refresh: watch::Sender<super::monitor::ProbeControl>,
    autostart_queries: watch::Sender<u64>,
}
impl Service {
    #[cfg(test)]
    pub(crate) fn start(paths: AppPaths) -> io::Result<Self> {
        Self::start_with_logs(paths, crate::logging::Feed::default())
    }
    pub(crate) fn start_with_logs(paths: AppPaths, logs: crate::logging::Feed) -> io::Result<Self> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (sender, receiver) = async_channel::bounded(1);
        let (tests, test_requests) = async_channel::bounded(32);
        let (updates, events) = async_channel::bounded(1);
        let (shutdown, cancellation) = watch::channel(false);
        let worker_shutdown = shutdown.clone();
        let observer = events.clone();
        let (monitor_target, monitor_receiver) = watch::channel(None);
        let (log_target, log_receiver) = watch::channel(None);
        let (probe_refresh, probe_receiver) =
            watch::channel(super::monitor::ProbeControl::default());
        let (autostart_queries, autostart_receiver) = watch::channel(0);
        let (runtime_updates, runtime_events) = async_channel::bounded(1);
        let runtime_observer = runtime_events.clone();
        let control_refresh = probe_refresh.clone();
        let foreground = probe_receiver.clone();
        let worker = std::thread::Builder::new()
            .name("suki-core".into())
            .spawn(move || {
                let mut actor = Actor::new(paths.clone(), updates, observer);
                actor.logs = logs;
                actor.monitor = monitor_target;
                actor.log_target = log_target;
                actor.control_refresh = control_refresh;
                let terminal_updates = actor.updates.clone();
                let terminal_observer = actor.observer.clone();
                runtime.block_on(async move {
                    let log_task = tokio::spawn(super::log_stream::run(
                        paths.clone(),
                        actor.logs.clone(),
                        log_receiver,
                        cancellation.clone(),
                    ));
                    let task = tokio::spawn(super::monitor::run(
                        paths,
                        monitor_receiver,
                        runtime_updates,
                        runtime_observer,
                        cancellation.clone(),
                        Some(test_requests),
                        Some(probe_receiver),
                    ));
                    let result = actor
                        .run(receiver, cancellation, autostart_receiver, foreground)
                        .await;
                    if let Err(error) = &result {
                        Actor::send_snapshot(
                            &Snapshot {
                                phase: Phase::Failed,
                                revision: 1,
                                error: Some(error.clone()),
                                ..Snapshot::default()
                            },
                            &terminal_updates,
                            &terminal_observer,
                        );
                    }
                    let _ = worker_shutdown.send(true);
                    task.await.map_err(|error| {
                        crate::logging::diagnostic_error("实时采集任务异常退出", error)
                    })?;
                    log_task.await.map_err(|error| {
                        crate::logging::diagnostic_error("内核日志采集任务异常退出", error)
                    })?;
                    result
                })
            })?;
        Ok(Self {
            tests,
            sender,
            events,
            shutdown,
            busy: Arc::new(AtomicBool::new(false)),
            next_id: 0,
            worker: Some(worker),
            runtime_events,
            probe_refresh,
            autostart_queries,
        })
    }

    pub(crate) fn test_delay(
        &mut self,
        test: crate::proxies::runtime::Test,
    ) -> Result<u64, String> {
        self.next_id = self.next_id.checked_add(1).ok_or("测速请求编号已耗尽")?;
        self.tests
            .try_send(super::delays::Request {
                id: self.next_id,
                test,
            })
            .map_err(|error| crate::logging::diagnostic_error("测速队列不可用", error))?;
        Ok(self.next_id)
    }
    pub(crate) fn refresh_autostart(&self) {
        self.autostart_queries
            .send_modify(|revision| *revision = revision.wrapping_add(1));
    }
    pub(crate) fn refresh_overview(&self) {
        log::debug!("开始刷新仪表盘");
        self.probe_refresh.send_modify(|control| {
            control.revision = control.revision.wrapping_add(1);
            control.proxies = control.proxies.wrapping_add(1);
        });
    }
    pub(super) fn set_visible(&self, visible: bool) {
        self.probe_refresh.send_if_modified(|control| {
            if control.visible == visible {
                return false;
            }
            control.visible = visible;
            true
        });
    }
    pub(crate) fn runtime_events(&self) -> async_channel::Receiver<Arc<super::Runtime>> {
        self.runtime_events.clone()
    }
    pub(crate) fn events(&self) -> async_channel::Receiver<Snapshot> {
        self.events.clone()
    }

    pub(crate) fn submit(&mut self, command: Command) -> Result<u64, ServiceError> {
        if self.sender.is_closed() {
            return Err(ServiceError::Closed);
        }
        if self
            .busy
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            return Err(ServiceError::Busy);
        }
        let reservation = Reservation(self.busy.clone());
        self.next_id = self
            .next_id
            .checked_add(1)
            .ok_or(ServiceError::RequestIdExhausted)?;
        self.sender
            .try_send(Request {
                id: self.next_id,
                command,
                _reservation: reservation,
            })
            .map_err(|_| ServiceError::Closed)?;
        Ok(self.next_id)
    }
    pub(crate) fn shutdown(&mut self) -> Option<JoinHandle<Result<(), String>>> {
        // Close foreground delivery while its executor is still alive. Cleanup
        // returns through the join result and cannot wake a destroyed UI task.
        self.runtime_events.close();
        self.events.close();
        let _ = self.shutdown.send(true);
        self.sender.close();
        self.worker.take()
    }

    pub(crate) fn prepare_exit(
        &mut self,
    ) -> Result<async_channel::Receiver<Result<(), String>>, ServiceError> {
        let (sender, receiver) = async_channel::bounded(1);
        self.submit(Command::PrepareExit(sender))?;
        Ok(receiver)
    }
}
impl Drop for Service {
    fn drop(&mut self) {
        self.runtime_events.close();
        self.events.close();
        let _ = self.shutdown.send(true);
        self.sender.close();
    }
}

pub(super) enum Process {
    Local(Child),
    Service(super::privileged::Session),
}
impl Process {
    pub(super) fn id(&self) -> Option<u32> {
        match self {
            Self::Local(child) => child.id(),
            Self::Service(session) => session.id(),
        }
    }
    pub(super) fn try_wait(&mut self) -> io::Result<Option<std::process::ExitStatus>> {
        match self {
            Self::Local(child) => child.try_wait(),
            Self::Service(_) => Ok(None),
        }
    }
    async fn wait(&mut self) -> io::Result<std::process::ExitStatus> {
        match self {
            Self::Local(child) => child.wait().await,
            Self::Service(_) => Err(io::Error::other("服务进程由后台服务持有")),
        }
    }
    async fn stop(&mut self) -> Result<(), String> {
        match self {
            Self::Local(child) => terminate(child).await,
            Self::Service(session) => session.stop().await,
        }
    }
}
pub(super) struct Running {
    child: Process,
    pub(super) pipe_suppressed: Arc<AtomicBool>,
    pub(super) launch: Launch,
    output: Option<tokio::task::JoinHandle<Result<(), String>>>,
    pub(super) log_settings: Option<watch::Sender<super::output::LogSettings>>,
    _lifetime: Option<super::ownership::Lifetime>,
    _execution: Option<suki_service::execution::CoreExecutionGuard>,
}
impl Running {
    pub(super) fn log_session(
        &self,
    ) -> Option<(
        suki_service::OwnerCredentials,
        suki_service::OwnerSessionProof,
    )> {
        match &self.child {
            Process::Service(session) => Some(session.owner_session()),
            Process::Local(_) => None,
        }
    }
    pub(super) fn is_service(&self) -> bool {
        matches!(self.child, Process::Service(_))
    }
}
struct ProviderSyncPlan {
    identity: (u64, u64),
    remaining: u8,
    next: std::time::Instant,
}
struct ProviderSyncTask {
    plan: ProviderSyncPlan,
    work: std::pin::Pin<Box<dyn Future<Output = Result<usize, String>>>>,
}
struct AutostartQuery {
    request: Option<u64>,
    task: tokio::task::JoinHandle<Result<bool, String>>,
}
pub(super) struct Actor {
    logs: crate::logging::Feed,
    pub(super) paths: AppPaths,
    pub(super) snapshot: Snapshot,
    pub(super) running: Option<Running>,
    validation: Option<Running>,
    pub(super) updates: async_channel::Sender<Snapshot>,
    pub(super) observer: async_channel::Receiver<Snapshot>,
    pub(super) transfer: Option<super::download::Transfer>,
    pub(super) http: crate::network::Http,
    staging: Option<tempfile::TempDir>,
    recovery: Option<super::install::Recovery>,
    upgrade_previous: Option<Launch>,
    pub(super) app_release: Option<crate::updates::Release>,
    versions_cached: Option<std::time::Instant>,
    geo_unknown: bool,
    resources_requested: bool,
    resource_error: Option<String>,
    rules_attempted: Option<(u64, u64)>,
    resources_refreshed: std::time::Instant,
    pub(super) override_attempts: std::collections::BTreeMap<u64, i64>,
    pub(super) profile_attempts: std::collections::BTreeMap<u64, i64>,
    pub(super) profile_schedule_started: i64,
    pub(super) monitor: watch::Sender<Option<super::monitor::Target>>,
    pub(super) log_target: watch::Sender<Option<super::monitor::Target>>,
    pub(super) control_refresh: watch::Sender<super::monitor::ProbeControl>,
    pub(super) runtime_warning: Option<String>,
    pub(super) deleted_overrides: std::collections::BTreeMap<u64, super::overrides::Deleted>,
    pub(super) deleted_profiles: std::collections::BTreeMap<u64, super::profiles::DeletedProfile>,
    pub(super) system_proxy: crate::system_proxy::Controller,
    exit_prepared: bool,
    health_failures: u8,
    owner_failures: u8,
    owner_recovery_successes: u8,
    missing_core_failures: u8,
    service_disconnect: Option<String>,
    core_disconnect: Option<String>,
    pub(super) selection_recovery: Option<super::proxy_control::SelectionRecovery>,
    provider_sync: Option<ProviderSyncPlan>,
    provider_sync_identity: Option<(u64, u64)>,
    provider_chain_refresh: bool,
    autostart_reconcile: Option<tokio::task::JoinHandle<Result<bool, String>>>,
}
impl Actor {
    fn new(
        paths: AppPaths,
        updates: async_channel::Sender<Snapshot>,
        observer: async_channel::Receiver<Snapshot>,
    ) -> Self {
        let preferences = super::Preferences::load(&paths).ok();
        Self {
            logs: crate::logging::Feed::default(),
            paths: paths.clone(),
            snapshot: Snapshot {
                preferences,
                ..Snapshot::default()
            },
            running: None,
            validation: None,
            updates,
            observer,
            transfer: None,
            http: crate::network::Http::default(),
            staging: None,
            recovery: None,
            upgrade_previous: None,
            app_release: None,
            versions_cached: None,
            geo_unknown: false,
            resources_requested: false,
            resource_error: None,
            rules_attempted: None,
            resources_refreshed: std::time::Instant::now(),
            profile_attempts: Default::default(),
            override_attempts: Default::default(),
            profile_schedule_started: chrono::Utc::now().timestamp(),
            deleted_profiles: Default::default(),
            deleted_overrides: Default::default(),
            monitor: watch::channel(None).0,
            log_target: watch::channel(None).0,
            control_refresh: watch::channel(super::monitor::ProbeControl::default()).0,
            runtime_warning: None,
            system_proxy: crate::system_proxy::Controller::new(paths),
            exit_prepared: false,
            health_failures: 0,
            owner_failures: 0,
            owner_recovery_successes: 0,
            missing_core_failures: 0,
            service_disconnect: None,
            core_disconnect: None,
            selection_recovery: None,
            provider_sync: None,
            provider_sync_identity: None,
            provider_chain_refresh: false,
            autostart_reconcile: None,
        }
    }
    pub(super) fn publish(&mut self, phase: Phase, error: Option<String>) {
        self.publish_snapshot(phase, error, false);
    }

    pub(super) fn publish_snapshot(
        &mut self,
        phase: Phase,
        error: Option<String>,
        error_logged: bool,
    ) {
        if let Ok(chain) = crate::proxies::chain_config::Config::load(&self.paths) {
            self.snapshot.chain = chain;
        }
        if let Ok(repository) = crate::storage::Repository::open(self.paths.clone())
            && let Ok(values) =
                crate::preferences::values(&repository, crate::preferences::SettingsKind::Dns)
        {
            self.snapshot.settings.insert("dns".into(), values);
        }
        self.snapshot.revision = self.snapshot.revision.saturating_add(1);
        self.snapshot.phase = phase;
        if phase != Phase::Starting {
            self.snapshot.startup_groups = None;
        }
        self.snapshot.reconnecting = phase == Phase::Ready
            && (self.service_disconnect.is_some() || self.core_disconnect.is_some());
        if phase == Phase::Failed {
            self.snapshot.tun = None;
        }
        self.snapshot.error = error;
        self.snapshot.error_logged = error_logged;
        self.snapshot.resources.refresh_files(&self.paths);
        self.snapshot.core_installed = Some(crate::bootstrap::require_core(&self.paths).is_ok());
        let mut notices = Vec::new();
        if let Some(notice) = crate::bootstrap::geodata_notice(&self.paths) {
            notices.push(notice);
        }
        self.snapshot.notice = (!notices.is_empty()).then(|| notices.join("\n"));
        if let Some(preferences) = &self.snapshot.preferences
            && let Ok(tun) = crate::configuration::tun::project(preferences.native())
        {
            self.snapshot.settings.insert("tun".into(), tun);
        }
        self.snapshot.pid = self.running.as_ref().and_then(|running| running.child.id());
        self.snapshot.profile = if phase == Phase::Ready {
            self.running
                .as_ref()
                .and_then(|running| running.launch.source.profile())
                .cloned()
        } else {
            None
        };
        if phase != Phase::Ready {
            self.snapshot.version = None;
        }
        if let Some(warning) = &self.runtime_warning {
            notices.push(warning.clone());
            self.snapshot.notice = Some(notices.join("\n"));
        }
        let disconnect = [
            self.service_disconnect.as_deref(),
            self.core_disconnect.as_deref(),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n");
        if !disconnect.is_empty() {
            notices.push(disconnect);
            self.snapshot.notice = Some(notices.join("\n"));
        }
        self.sync_monitor();
        if phase == Phase::Ready && self.running.is_some() {
            self.queue_provider_sync();
        } else if self.running.is_none() {
            self.provider_sync = None;
            self.provider_sync_identity = None;
            self.provider_chain_refresh = false;
        }
        Self::send_snapshot(&self.snapshot, &self.updates, &self.observer);
    }

    pub(super) fn send_snapshot(
        snapshot: &Snapshot,
        updates: &async_channel::Sender<Snapshot>,
        observer: &async_channel::Receiver<Snapshot>,
    ) {
        // Coalesce progress and lifecycle updates on the same bounded stream.
        if let Err(async_channel::TrySendError::Full(snapshot)) = updates.try_send(snapshot.clone())
        {
            let _ = observer.try_recv();
            let _ = updates.try_send(snapshot);
        }
    }

    pub(super) fn progress(&mut self, label: &str) {
        self.snapshot.progress = Some(super::TransferProgress::pending(label));
        self.publish(self.snapshot.phase, None);
    }

    fn update_disconnect(&mut self, service: Option<String>, core: Option<String>) {
        if self.service_disconnect == service && self.core_disconnect == core {
            return;
        }
        if self.service_disconnect.is_some() && service.is_none() {
            log::info!("后台服务状态获取已恢复");
        }
        if self.core_disconnect.is_some() && core.is_none() {
            log::info!("内核状态获取已恢复");
        }
        self.service_disconnect = service;
        self.core_disconnect = core;
        self.publish_snapshot(
            self.snapshot.phase,
            self.snapshot.error.clone(),
            self.snapshot.error_logged,
        );
    }

    async fn run(
        mut self,
        receiver: async_channel::Receiver<Request>,
        mut shutdown: watch::Receiver<bool>,
        mut autostart_queries: watch::Receiver<u64>,
        mut foreground: watch::Receiver<super::monitor::ProbeControl>,
    ) -> Result<(), String> {
        let ownership = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(
                self.paths
                    .directory(crate::storage::DirectoryKind::Core)
                    .join(".owner.lock"),
            )
            .map_err(|error| {
                crate::logging::diagnostic_error("无法建立本应用内核目录所有权", error)
            })?;
        if ownership.try_lock().is_err() {
            self.publish(
                Phase::Failed,
                Some("另一个 Suki Clash 实例正在管理此用户目录；请先退出另一个实例".into()),
            );
            self.updates.close();
            return Ok(());
        }
        let _ownership = ownership;
        let mut polling = tokio::time::interval(Duration::from_millis(250));
        let mut health = tokio::time::interval(Duration::from_secs(2));
        let mut state_poll = tokio::time::interval(Duration::from_secs(30));
        let mut owner_poll = tokio::time::interval(Duration::from_secs(5));
        let mut subscription_timer = tokio::time::interval(Duration::from_secs(30));
        for timer in [
            &mut polling,
            &mut health,
            &mut state_poll,
            &mut owner_poll,
            &mut subscription_timer,
        ] {
            timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        }
        let mut visible = foreground.borrow().visible;
        if let Err(error) = self.refresh_profiles() {
            self.publish(Phase::Failed, Some(error));
        }
        match crate::proxies::preferences::Preferences::load(&self.paths) {
            Ok(preferences) => self.snapshot.proxy_preferences = preferences,
            Err(error) => self.publish(self.snapshot.phase, Some(error)),
        }
        self.publish(Phase::Preparing, None);
        let preparation_started = Instant::now();
        let prepared = super::install::recover_pending(&self.paths)
            .and_then(|()| {
                let repository = crate::storage::Repository::open(self.paths.clone())
                    .map_err(crate::logging::error_message)?;
                crate::preferences::initialize(&repository).map_err(crate::logging::error_message)
            })
            .and_then(|()| {
                let preferences = super::Preferences::load(&self.paths)?;
                let [native, _] = super::Preferences::paths(&self.paths);
                if !native.exists() {
                    preferences.save(&self.paths)?;
                }
                self.snapshot.preferences = Some(preferences);
                Ok(())
            })
            .and_then(|()| crate::bootstrap::bundle_directory())
            .and_then(|bundle| {
                crate::bootstrap::prepare(&self.paths, &bundle, || *shutdown.borrow())
            });
        log::debug!(
            "启动资源准备结束，耗时 {} ms，成功 {}",
            preparation_started.elapsed().as_millis(),
            prepared.is_ok()
        );
        match prepared {
            Ok(()) => {
                let started = tokio::select! {
                    biased;
                    _ = shutdown.changed() => Err("应用退出，启动已取消".to_owned()),
                    result = self.startup() => result,
                };
                if let Err(error) = started {
                    let phase = if self.running.is_some() && self.snapshot.phase == Phase::Ready {
                        Phase::Ready
                    } else {
                        Phase::Failed
                    };
                    self.publish(phase, Some(error));
                }
            }
            Err(error) => self.publish(Phase::Failed, Some(error)),
        }
        self.snapshot.progress = None;
        self.publish(self.snapshot.phase, self.snapshot.error.clone());
        let mut autostart_query: Option<AutostartQuery> = None;
        let mut provider_task: Option<ProviderSyncTask> = None;
        loop {
            if *shutdown.borrow() {
                break;
            }
            if provider_task.as_ref().is_some_and(|task| {
                task.plan.identity != (self.snapshot.generation, self.snapshot.monitor_epoch)
                    || self.snapshot.phase != Phase::Ready
            }) {
                provider_task = None;
            }
            tokio::select! {
                biased;
                _ = shutdown.changed() => break,
                result = async { match self.autostart_reconcile.as_mut() { Some(task) => task.await, None => std::future::pending().await } }, if self.autostart_reconcile.is_some() => {
                    self.autostart_reconcile = None;
                    self.record_autostart_reconcile(result);
                    self.publish_snapshot(self.snapshot.phase, self.snapshot.error.clone(), self.snapshot.error_logged);
                }
                changed = foreground.changed() => {
                    if changed.is_err() { break; }
                    let next_visible = foreground.borrow_and_update().visible;
                    if !visible && next_visible { state_poll.reset_immediately(); }
                    visible = next_visible;
                }
                changed = autostart_queries.changed(), if !self.exit_prepared && self.autostart_reconcile.is_none() => {
                    if changed.is_err() { break; }
                    autostart_queries.borrow_and_update();
                    if autostart_query.is_none() {
                        autostart_query = Some(AutostartQuery {
                            request: self.snapshot.request_id,
                            task: tokio::task::spawn_blocking(crate::desktop::autostart::enabled),
                        });
                    }
                }
                result = async { match autostart_query.as_mut() { Some(query) => (&mut query.task).await, None => std::future::pending().await } }, if autostart_query.is_some() => {
                    let Some(query) = autostart_query.take() else { continue; };
                    if query.request == self.snapshot.request_id {
                        let actual = result.unwrap_or_else(|error| Err(format!("读取自启动状态的任务异常：{error}")));
                        self.snapshot.autostart = Some(actual);
                        self.publish_snapshot(self.snapshot.phase, self.snapshot.error.clone(), self.snapshot.error_logged);
                    }
                }
                request = receiver.recv() => {
                    let Ok(request) = request else { break; };
                    // Cancel reads before a command can change the runtime.
                    if let Some(mut task) = provider_task.take() {
                        task.plan.next = Instant::now() + Duration::from_secs(15);
                        self.provider_sync = Some(task.plan);
                    }
                    if matches!(&request.command, Command::PrepareExit(_) | Command::LocalBackup(super::local_backup::Command::Restore(_)) | Command::Gist(super::gist::Command::Restore(_))) {
                        self.finish_autostart_reconcile().await;
                    }
                    if !matches!(&request.command, Command::PrepareExit(_)) {
                        self.exit_prepared = false;
                    }
                    if matches!(&request.command, Command::Start | Command::Stop | Command::Restart | Command::PlatformService(_)) {
                        self.health_failures = 0;
                        self.owner_failures = 0;
                        self.owner_recovery_successes = 0;
                        self.missing_core_failures = 0;
                    }
                    self.snapshot.request_id = Some(request.id);
                    let operation_name = request.command.operation();
                    log::debug!("开始{operation_name}");
                    log::trace!("请求 {}，内核代次 {}，配置修订 {}", request.id, self.snapshot.generation, self.snapshot.monitor_epoch);
                    if let Command::Settings { kind, patch } = &request.command {
                        log::trace!("修改 {} 设置，字段 {}", kind.id(), patch.keys().cloned().collect::<Vec<_>>().join("、"));
                    }
                    self.snapshot.operation_active=true;
                    self.snapshot.operation_committed=false;
                    self.snapshot.proxy_selection=None;
                    self.snapshot.operation_module=Some(if matches!(&request.command,Command::Profiles(_)) {"profiles"} else if matches!(&request.command,Command::Overrides(_)|Command::ScriptLogs(_)){"overrides"}else {"core"});
                    self.snapshot.information=None;
                    self.snapshot.recovery=None;
                    self.runtime_warning=None;
                    let chain_candidates=matches!(&request.command,Command::ChainCandidates);
                    let update_shutdown = shutdown.clone();
                    let operation = async {
                        if self.running.is_some()
                            && self.snapshot.chain.enabled
                            && !self.snapshot.chain.sources.is_empty()
                            && (matches!(&request.command, Command::Restart)
                                || matches!(&request.command, Command::Chain(change) if change.desired.enabled)
                                || matches!(&request.command, Command::Settings { kind: crate::preferences::SettingsKind::Core | crate::preferences::SettingsKind::Tun | crate::preferences::SettingsKind::Resources | crate::preferences::SettingsKind::Dns | crate::preferences::SettingsKind::Sniffer, .. }))
                        {
                            self.provider_sync_identity = None;
                            self.sync_provider_cache().await?;
                            if self.provider_sync.is_some() { return Err("代理链来源尚未稳定，请等待缓存同步完成后重试".into()); }
                        }
                        match request.command.clone() {
                            Command::WindowsNetwork(request)=>{
                                self.snapshot.operation_module=Some("windows-network");
                                #[cfg(windows)] {
                                    super::privileged::require_ready().await?;
                                    let credentials=super::service_identity::current_owner_credentials_for_root(self.paths.data()).map_err(crate::logging::error_message)?;
                                    let firewall=matches!(request,suki_service::windows_network::Request::RebuildFirewall);
                                    let apps=suki_service::response_data(suki_service::windows_network(&credentials,request).await.map_err(|error|error.to_string())?).map_err(|error|error.to_string())?;
                                    if !firewall{self.snapshot.uwp_apps=apps;}
                                    else{self.snapshot.information=Some("防火墙规则已重建".into());}
                                    Ok(())
                                }
                                #[cfg(not(windows))] {let _=request;Err("UWP／防火墙仅支持 Windows".into())}
                            },
                            Command::Gist(command) => self.gist(command).await,
                            Command::LocalBackup(command) => self.local_backup(command).await,
                            Command::Diagnostics(target) => {
                                let service_log = async {
                                    let credentials = super::service_identity::current_owner_credentials_for_root(self.paths.data())
                                        .map_err(crate::logging::error_message)?;
                                    let reply = suki_service::get_service_log_snapshot(&credentials).await
                                        .map_err(|error| error.to_string())?;
                                    suki_service::response_data(reply).map_err(|error| error.to_string())
                                }.await;
                                let paths = self.paths.clone();
                                let logs = self.logs.clone();
                                tokio::task::spawn_blocking(move || {
                                    let repository = crate::storage::Repository::open(paths)
                                        .map_err(crate::logging::error_message)?;
                                    crate::diagnostics::export(&repository, &logs, &target,
                                        service_log.as_deref().map_err(String::as_str)).map(|_| ())
                                }).await.map_err(|error| crate::logging::diagnostic_error("诊断导出任务异常退出", error))??;
                                self.completed("诊断包已导出".into());
                                Ok(())
                            },
                            Command::AppUpdate(command) => self.app_update(command, update_shutdown).await,
                            Command::ToggleSystemProxy => self.toggle_system_proxy().await,
                            Command::ToggleTun => {
                                let current=self.running.as_ref().ok_or("内核未就绪，无法切换虚拟网卡")?.launch.client.tun_enabled().await?;
                                self.patch(crate::storage::Values::from([("IsTunEnabled".into(),(!current).to_string())])).await
                            },
                            Command::PlatformService(action)=>self.platform_action(action).await,
                            Command::Profiles(command) => self.profiles(command).await,
                            Command::Overrides(change)=>self.overrides(change).await,
                            Command::ScriptLogs(id)=>self.script_logs(id),
                            Command::CheckDocument {kind,content}=>{
                                let result=if kind==crate::profiles::model::DocumentKind::JavaScript {crate::configuration::script::validate(&content)}else {crate::configuration::compose(content.as_bytes(),None,&Default::default()).map(|_|()).map_err(crate::logging::error_message)};
                                if result.is_ok(){self.completed("配置语法有效".into());}result
                            },
                            Command::Start => self.start().await,
                            Command::Stop => self.stop().await,
                            Command::PrepareExit(reply) => {
                                let result = self.prepare_exit().await;
                                // Only the exit coordinator reports this failure to the user.
                                let _ = reply.try_send(result);
                                Ok(())
                            },
                            Command::Restart => self.restart().await,
                            Command::Activate(id) => self.activate(id).await,
                            Command::Settings { kind, patch } => self.save_settings(kind, patch).await,
                            Command::Tunnel(change) => self.change_tunnel(change).await,
                            Command::Interfaces => match super::interfaces::list().await { Ok(interfaces) => { self.snapshot.interfaces = interfaces; Ok(()) }, Err(error) => Err(error) },
                            Command::ProxyPreferences { profile, change } => {
                                if crate::configuration::selected_profile(&self.paths)? != profile { return Err("订阅已切换，请重新编辑".into()); }
                                let mut preferences = crate::proxies::preferences::Preferences::load(&self.paths)?;
                                preferences.update(profile, change)?;
                                preferences.save(&self.paths)?;
                                self.snapshot.proxy_preferences = preferences;
                                Ok(())
                            },
                            Command::Proxy(action)=>self.proxy_action(action).await,
                            Command::Chain(change)=>self.change_chain(change).await,
                            Command::Connections(action)=>self.connection_action(action).await,
                            Command::ProxyNames => match &self.running { Some(running) => match running.launch.client.proxy_names().await { Ok(names) => { self.snapshot.proxy_names = names; Ok(()) }, Err(error) => Err(error) }, None => Err("内核未运行，无法读取代理列表".into()) },
                            Command::RuntimeConfig | Command::ChainCandidates => {
                                let candidates=chain_candidates;
                                self.snapshot.runtime_yaml = Some(if let Some(running) = &self.running { running.launch.composed.clone() } else { Launch::preview(&self.paths).await?.composed });
                                if candidates {
                                    if self.running.is_some() { self.sync_provider_cache().await?; }
                                    let mut root:serde_yaml_ng::Value=serde_yaml_ng::from_str(self.snapshot.runtime_yaml.as_deref().ok_or("运行配置不可用")?).map_err(|error| crate::logging::rejected("运行配置无效", error))?;
                                    let (definitions,sources,errors)=crate::proxies::chain_sources::candidates(&root,&self.paths.directory(crate::storage::DirectoryKind::Core));
                                    root["proxies"]=serde_yaml_ng::Value::Sequence(definitions.into_values().collect());
                                    self.snapshot.chain_sources=sources;
                                    self.snapshot.runtime_yaml=Some(serde_yaml_ng::to_string(&root).map_err(|error| crate::logging::diagnostic_error("无法编码链式候选配置", error))?);
                                    if !errors.is_empty(){self.runtime_warning=Some(crate::failure::join(&errors));}
                                }
                                Ok(())
                            },
                            Command::Validate => self.validate_current().await,
                            Command::FlushFakeIp => self.flush_fake_ip().await,
                            Command::UpdateGeo => self.update_geo().await,
                            Command::UpdateDatabase(database) => self.update_database(database).await,
                            Command::Rules => self.refresh_rules().await,
                            Command::Resources => {
                                self.resources_requested = true;
                                let result = self.refresh_resources().await;
                                self.resource_error = result.as_ref().err().cloned();
                                result
                            },
                            Command::UpdateProviders { kind, name, generation } => self.update_providers(kind, name, generation).await,
                            Command::CheckUpdate(selection) => self.check_update(selection).await,
                            Command::Install(selection) => self.install(selection).await,
                            Command::Versions{refresh} => self.versions(refresh).await,
                        }
                    };
                    // Service installation and machine network writes have an external commit point.
                    // Finish their acknowledged result before exit cleanup instead of abandoning the owner.
                    let result = if matches!(&request.command,Command::PlatformService(_)|Command::WindowsNetwork(_)|Command::AppUpdate(_)|Command::LocalBackup(_)|Command::Gist(super::gist::Command::Restore(_) | super::gist::Command::Create | super::gist::Command::Delete(_) | super::gist::Command::Configure { .. })) {
                        operation.await
                    }else{tokio::select! {
                        biased;
                        _ = shutdown.changed() => Err("应用退出，内核操作已取消".to_owned()),
                        result = operation => result,
                    }};
                    let sync_proxy=matches!(&request.command,Command::Settings{kind:crate::preferences::SettingsKind::Core,..});
                    let result = match result {
                        Ok(()) if sync_proxy => self.sync_system_proxy().await,
                        Ok(())=>Ok(()),
                        Err(error) => Err(error),
                    };
                    if matches!(&request.command, Command::Proxy(_)) {
                        self.control_refresh.send_modify(|control| control.proxies = request.id);
                    }
                    self.snapshot.operation_active=false;
                    self.snapshot.progress=None;
                    if let Err(error) = result {
                        if matches!(&request.command, Command::Resources) {
                            log::error!("外部资源获取失败");
                            log::trace!("外部资源获取失败，原因 {error}");
                        } else if self.snapshot.operation_committed {
                            log::error!("{error}（{operation_name}，部分更改已提交）");
                        } else {
                            log::error!("{error}（{operation_name}）");
                        }
                        // Preparation failure must preserve an existing ready child.
                        let phase = if matches!(&request.command, Command::Gist(_) | Command::LocalBackup(_) | Command::AppUpdate(_) | Command::Diagnostics(_)) { self.snapshot.phase } else if self.running.is_some() && self.snapshot.phase == Phase::Ready { Phase::Ready } else { Phase::Failed };
                        self.publish_snapshot(phase, Some(error), true);
                    } else {
                        log::debug!("{}已完成", operation_name);
                        self.publish(self.snapshot.phase,None);
                    }
                    drop(request);
                }
                result = async { match provider_task.as_mut() { Some(task) => task.work.as_mut().await, None => std::future::pending().await } }, if provider_task.is_some() => {
                    if let Some(task) = provider_task.take()
                        && let Err(error) = self.finish_provider_sync(task.plan, result) {
                        self.publish(self.snapshot.phase, Some(error));
                    }
                }
                _ = subscription_timer.tick(), if !self.exit_prepared => {
                    // Automatic updates use the same lifecycle owner as user commands.
                    if let Some(mut task) = provider_task.take() {
                        task.plan.next = Instant::now() + Duration::from_secs(15);
                        self.provider_sync = Some(task.plan);
                    }
                    let result=tokio::select! { biased; _=shutdown.changed()=>break, result=async {let profiles=self.automatic_profiles().await;let overrides=self.automatic_overrides().await;let errors=profiles.err().into_iter().chain(overrides.err()).collect::<Vec<_>>();if errors.is_empty(){Ok(())}else{Err(crate::failure::join(&errors))}}=>result };
                    if let Err(error)=result {self.publish(self.snapshot.phase,Some(error));}
                    else {self.publish_snapshot(self.snapshot.phase,self.snapshot.error.clone(),self.snapshot.error_logged);}
                },
                _ = polling.tick() => self.observe_exit().await,
                _ = owner_poll.tick(), if !self.exit_prepared => {
                    tokio::select! { biased; _=shutdown.changed()=>break, _=self.observe_service_owner()=>{} }
                },
                _ = state_poll.tick(), if visible && !self.exit_prepared => {
                    tokio::select! { biased; _=shutdown.changed()=>break, _=self.observe_health()=>{} }
                },
                _ = health.tick(), if !self.exit_prepared => {
                    if let Err(error) = self.poll_system_proxy().await
                        && self.snapshot.error.as_ref() != Some(&error) {
                            self.publish(self.snapshot.phase, Some(error));
                    }
                    if visible && self.resources_requested
                        && self.resources_refreshed.elapsed() >= Duration::from_secs(10)
                        && self.snapshot.phase == Phase::Ready {
                        let was_failed = self.snapshot.resources.error.is_some();
                        match self.refresh_resources().await {
                            Ok(()) => {
                                if was_failed { log::info!("外部资源获取已恢复"); }
                                self.publish_snapshot(self.snapshot.phase, self.snapshot.error.clone(), self.snapshot.error_logged);
                            },
                            Err(error) => {
                                if !was_failed { log::debug!("外部资源获取失败"); }
                                log::trace!("外部资源获取失败，原因 {error}");
                                self.publish_snapshot(self.snapshot.phase, self.snapshot.error.clone(), self.snapshot.error_logged);
                            }
                        }
                    }
                    if self.snapshot.phase == Phase::Ready && self.rules_attempted != Some((self.snapshot.generation,self.snapshot.monitor_epoch)) && (self.snapshot.rules.generation, self.snapshot.rules.epoch) != (self.snapshot.generation, self.snapshot.monitor_epoch) {
                        self.rules_attempted = Some((self.snapshot.generation,self.snapshot.monitor_epoch));
                        let result=tokio::select! { biased; _=shutdown.changed()=>break, result=self.refresh_rules()=>result };
                        if let Err(error)=result { self.publish(self.snapshot.phase,Some(error)); }
                        else { self.publish(self.snapshot.phase,None); }
                    }
                    if self.snapshot.phase == Phase::Ready {
                        if provider_task.is_none() && self.provider_sync.as_ref().is_some_and(|plan| std::time::Instant::now() >= plan.next) {
                            provider_task = self.take_provider_sync();
                        }
                        if self.provider_chain_refresh {
                            provider_task = None;
                            self.provider_chain_refresh = false;
                            let refreshed = tokio::select! {
                                biased;
                                _ = shutdown.changed() => break,
                                result = self.refresh_provider_chain() => result,
                            };
                            if let Err(error) = refreshed { self.publish(self.snapshot.phase, Some(error)); }
                        }
                        let restored = tokio::select! {
                            biased;
                            _ = shutdown.changed() => break,
                            result = self.settle_proxy_selections() => result,
                        };
                        if let Err(error) = restored { self.publish(Phase::Ready, Some(error)); }
                    }
                }
            }
        }
        drop(provider_task);
        self.finish_autostart_reconcile().await;
        let result = self.stop_validation().await;
        self.transfer = None;
        self.staging = None;
        let stopped = if self.exit_prepared {
            Ok(())
        } else {
            self.stop().await
        };
        let recovered = if stopped.is_ok()
            && let Some(recovery) = self.recovery.take()
        {
            recovery.restore()
        } else {
            Ok(())
        };
        self.upgrade_previous = None;
        let result = match (result, stopped) {
            (Err(validation), Err(child)) => Err(format!(
                "校验进程清理失败：{validation}；运行进程清理失败：{child}"
            )),
            (Err(error), _) | (_, Err(error)) => Err(error),
            _ => Ok(()),
        };
        let result = result.and(recovered);
        if let Err(error) = &result {
            self.publish(Phase::Failed, Some(format!("退出清理失败：{error}")));
            log::error!("退出时无法确认应用内核进程已结束：{error}");
        }
        if let Some(query) = autostart_query {
            let _ = query.task.await;
        }
        self.updates.close();
        result
    }

    async fn observe_service_owner(&mut self) {
        if self.snapshot.phase != Phase::Ready {
            return;
        }
        let Some(running) = &mut self.running else {
            return;
        };
        let Process::Service(session) = &mut running.child else {
            return;
        };
        let result = match session.status().await {
            Ok(status) => {
                self.owner_failures = 0;
                let settling = matches!(
                    status.service_state,
                    suki_service::ServiceLifecycleState::Starting
                        | suki_service::ServiceLifecycleState::RecoveringCore
                );
                self.missing_core_failures = if status.core_pid.is_none() && !settling {
                    self.missing_core_failures + 1
                } else {
                    0
                };
                if self.missing_core_failures < 3 {
                    Ok(status)
                } else {
                    Err(super::privileged::SessionFailure::CoreStopped(
                        status
                            .last_core_exit_reason
                            .unwrap_or_else(|| format!("{:?}", status.service_state)),
                    )
                    .into())
                }
            }
            Err(error) => Err(error),
        };
        match result {
            Ok(_) => {
                self.owner_failures = 0;
                if self.service_disconnect.is_some() {
                    self.owner_recovery_successes = self.owner_recovery_successes.saturating_add(1);
                    if self.owner_recovery_successes < 3 {
                        return;
                    }
                }
                self.owner_recovery_successes = 0;
                let pid = running.child.id();
                self.update_disconnect(None, self.core_disconnect.clone());
                if self.snapshot.pid != pid {
                    self.snapshot.pid = pid;
                    self.publish_snapshot(
                        self.snapshot.phase,
                        self.snapshot.error.clone(),
                        self.snapshot.error_logged,
                    );
                }
            }
            Err(error) => {
                let unreachable = suki_service::is_read_unavailable(&error);
                self.owner_failures = self.owner_failures.saturating_add(1);
                self.owner_recovery_successes = 0;
                let error = error.to_string();
                if unreachable {
                    log::trace!("后台服务状态获取失败，原因 {error}");
                    if self.owner_failures < 3 {
                        return;
                    }
                    self.update_disconnect(
                        Some("后台服务状态获取失败".into()),
                        self.core_disconnect.clone(),
                    );
                    #[cfg(windows)]
                    if self.owner_failures >= 3
                        && matches!(suki_service::service_transport_expected().await, Ok(false))
                    {
                        let error = match self.release_unreachable_runtime().await {
                            Ok(()) => "后台服务已停止".to_owned(),
                            Err(cleanup) => {
                                crate::failure::join(["后台服务已停止".to_owned(), cleanup])
                            }
                        };
                        self.publish(Phase::Failed, Some(error));
                    }
                    return;
                }
                let error = match self.release_unreachable_runtime().await {
                    Ok(()) => error,
                    Err(cleanup) => crate::failure::join([error, cleanup]),
                };
                self.publish(Phase::Failed, Some(error));
            }
        }
    }

    async fn observe_health(&mut self) {
        if self.snapshot.phase != Phase::Ready {
            return;
        }
        let Some(running) = &self.running else {
            return;
        };
        let result = async {
            let version = running.launch.client.version().await?;
            let tun = running.launch.client.tun_enabled().await?;
            Ok::<_, String>((version, tun))
        }
        .await;
        self.observe_exit().await;
        if self.snapshot.phase != Phase::Ready {
            return;
        }
        match result {
            Ok((version, tun)) => {
                self.health_failures = 0;
                self.update_disconnect(self.service_disconnect.clone(), None);
                if self.snapshot.version.as_ref() != Some(&version)
                    || self.snapshot.tun != Some(tun)
                {
                    self.snapshot.version = Some(version);
                    self.snapshot.tun = Some(tun);
                    self.publish_snapshot(
                        self.snapshot.phase,
                        self.snapshot.error.clone(),
                        self.snapshot.error_logged,
                    );
                }
            }
            Err(error) => {
                self.health_failures = self.health_failures.saturating_add(1);
                if self.health_failures < 3 {
                    log::trace!("{error}（内核状态，将自动重试）");
                    return;
                }
                self.snapshot.tun = None;
                log::trace!("内核状态获取失败，原因 {error}");
                self.update_disconnect(
                    self.service_disconnect.clone(),
                    Some("内核状态获取失败".into()),
                );
            }
        }
    }

    async fn release_unreachable_runtime(&mut self) -> Result<(), String> {
        self.service_disconnect = None;
        self.core_disconnect = None;
        let mut errors = Vec::new();
        if let Err(error) = self.mark_runtime_failed().await {
            errors.push(error);
        }
        // A new service session stops the previous core before starting its replacement.
        // A local child must be reaped before releasing its execution guard.
        if let Some(running) = self.running.as_mut()
            && let Process::Local(child) = &mut running.child
            && let Err(error) = terminate(child).await
        {
            errors.push(error);
            return Err(crate::failure::join(errors));
        }
        if let Some(mut running) = self.running.take()
            && let Some(output) = running.output.take()
        {
            output.abort();
            let _ = output.await;
        }
        #[cfg(target_os = "macos")]
        self.system_proxy.detach_service_session();
        if errors.is_empty() {
            Ok(())
        } else {
            Err(crate::failure::join(errors))
        }
    }

    fn queue_provider_sync(&mut self) {
        let identity = (self.snapshot.generation, self.snapshot.monitor_epoch);
        if self.provider_sync_identity == Some(identity) {
            return;
        }
        self.provider_sync_identity = Some(identity);
        self.provider_sync = Some(ProviderSyncPlan {
            identity,
            remaining: 4,
            next: std::time::Instant::now() + Duration::from_secs(15),
        });
    }
    fn take_provider_sync(&mut self) -> Option<ProviderSyncTask> {
        let plan = self.provider_sync.take()?;
        if plan.identity != (self.snapshot.generation, self.snapshot.monitor_epoch) {
            return None;
        }
        let running = self.running.as_ref()?;
        let client = running.launch.client.clone();
        let composed = running.launch.composed.clone();
        let paths = self.paths.clone();
        let session = match &running.child {
            Process::Service(session) => Some(session.clone()),
            Process::Local(_) => None,
        };
        Some(ProviderSyncTask {
            plan,
            work: Box::pin(async move {
                match session {
                    Some(session) => session.sync_providers(&client, &composed, &paths).await,
                    None => super::provider_sync::sync_local(&client, &composed, &paths).await,
                }
            }),
        })
    }
    fn finish_provider_sync(
        &mut self,
        mut plan: ProviderSyncPlan,
        result: Result<usize, String>,
    ) -> Result<(), String> {
        if plan.identity != (self.snapshot.generation, self.snapshot.monitor_epoch)
            || self.running.is_none()
        {
            return Ok(());
        }
        let pending = result?;
        if pending == 0 {
            self.provider_chain_refresh = true;
            return Ok(());
        }
        plan.remaining -= 1;
        if plan.remaining == 0 {
            return Err(format!(
                "Provider缓存同步已停止：{pending} 项来源仍未稳定，请更新来源或重启后重试"
            ));
        }
        plan.next = std::time::Instant::now() + Duration::from_secs(15);
        self.provider_sync = Some(plan);
        Ok(())
    }
    pub(super) async fn sync_provider_cache(&mut self) -> Result<(), String> {
        self.queue_provider_sync();
        if let Some(task) = self.take_provider_sync() {
            let result = task.work.await;
            self.finish_provider_sync(task.plan, result)?;
        }
        Ok(())
    }

    async fn refresh_provider_chain(&mut self) -> Result<(), String> {
        let chain = crate::proxies::chain_config::Config::load(&self.paths)?;
        if !chain.enabled || chain.sources.is_empty() {
            return Ok(());
        }
        let running = self
            .running
            .as_ref()
            .ok_or("内核未运行，无法重新绑定代理链")?;
        let candidate =
            Launch::with_chain(&self.paths, running.launch.source.clone(), chain).await?;
        if candidate.composed == running.launch.composed {
            return Ok(());
        }
        self.apply_profile_candidate(candidate, || Ok(())).await?;
        self.sync_system_proxy().await
    }

    async fn refresh_rules(&mut self) -> Result<(), String> {
        let running = self
            .running
            .as_ref()
            .filter(|_| self.snapshot.phase == Phase::Ready)
            .ok_or("内核未就绪，无法读取规则")?;
        self.snapshot.rules = Arc::new(
            running
                .launch
                .client
                .rules(self.snapshot.generation, self.snapshot.monitor_epoch)
                .await?,
        );
        Ok(())
    }

    async fn prepare(&mut self) -> Result<Launch, String> {
        let launch = Launch::prepare(&self.paths).await?;
        self.validate(launch).await
    }

    pub(super) async fn validate(&mut self, launch: Launch) -> Result<Launch, String> {
        self.sync_service_geo().await?;
        let launch = launch;
        if self.validation.is_some() {
            return Err("上一次校验进程尚未确认退出，请先停止内核任务".into());
        }
        let mut validator = launch
            .command(true)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|error| {
                log::error!(
                    "启动内核校验进程失败：{}",
                    crate::logging::error_chain(&error)
                );
                format!("无法启动内核校验：{}", error.kind())
            })?;
        let pipe_suppressed = Default::default();
        let captured = match (validator.stdout.take(), validator.stderr.take()) {
            (Some(stdout), Some(stderr)) => Some(super::output::capture(
                self.paths.clone(),
                self.logs.clone(),
                stdout,
                stderr,
                launch.redactions(),
                self.snapshot
                    .preferences
                    .as_ref()
                    .ok_or("内核日志设置尚未读取")?
                    .log_limits(),
                Arc::clone(&pipe_suppressed),
            )),
            _ => None,
        };
        let (output, log_settings) = captured.map_or((None, None), |(task, settings)| {
            (Some(task), Some(settings))
        });
        self.validation = Some(Running {
            child: Process::Local(validator),
            pipe_suppressed,
            launch,
            output,
            log_settings,
            _lifetime: None,
            _execution: None,
        });
        let lifetime = super::ownership::Lifetime::attach(
            match &self.validation.as_ref().ok_or("校验进程已失效")?.child {
                Process::Local(child) => child,
                Process::Service(_) => return Err("校验进程归属无效".into()),
            },
        );
        match lifetime {
            Ok(lifetime) => {
                if let Some(validation) = &mut self.validation {
                    validation._lifetime = Some(lifetime);
                }
            }
            Err(cause) => {
                self.stop_validation()
                    .await
                    .map_err(|cleanup| format!("{cause}；校验清理失败：{cleanup}"))?;
                return Err(cause);
            }
        }
        let downloading = crate::bootstrap::geodata_notice(&self.paths).is_some();
        if downloading {
            self.progress("校验配置 · 按需下载 Geo 数据");
        }
        let budget = Duration::from_secs(if downloading { 120 } else { 5 });
        let validation = self.validation.as_mut().ok_or("校验进程不存在")?;
        let result = tokio::time::timeout(budget, validation.child.wait()).await;
        if matches!(&result, Ok(Ok(_)))
            && let Some(output) = validation.output.take()
            && let Err(error) = await_output(output).await
        {
            self.validation = None;
            return Err(error);
        }
        match result {
            Ok(Ok(status)) if status.success() => self
                .validation
                .take()
                .map(|running| running.launch)
                .ok_or("校验结果已失效".into()),
            Ok(Ok(status)) => {
                self.validation = None;
                Err(format!(
                    "内核拒绝候选配置（退出状态 {status}）；保留原运行配置{}",
                    if downloading {
                        "；Geo 数据下载可能失败，请检查网络"
                    } else {
                        ""
                    }
                ))
            }
            result => {
                let failure = if result.is_err() {
                    if downloading {
                        "内核配置校验超时；请检查 Geo 数据下载网络"
                    } else {
                        "内核配置校验超时"
                    }
                } else {
                    "等待内核校验失败"
                };
                let cleanup = self.stop_validation().await;
                Err(match cleanup {
                    Ok(()) => failure.into(),
                    Err(error) => format!("{failure}；校验进程清理失败：{error}"),
                })
            }
        }
    }

    async fn stop_validation(&mut self) -> Result<(), String> {
        if let Some(validation) = self.validation.as_mut() {
            validation.child.stop().await?;
            let output = validation.output.take();
            self.validation = None;
            if let Some(output) = output {
                await_output(output).await?;
            }
        }
        Ok(())
    }

    async fn restart(&mut self) -> Result<(), String> {
        // Prepare before disrupting a ready child; retain its immutable config
        // and private endpoint until a replacement has actually become ready.
        let launch = self.prepare().await?;
        self.replace(launch, true).await
    }

    async fn activate(&mut self, id: u64) -> Result<(), String> {
        let source = crate::configuration::Source::from_profile(&self.paths, id)?;
        let name = source
            .profile()
            .map_or_else(String::new, |profile| profile.name().to_owned());
        log::debug!("开始合成并校验订阅配置 {name}");
        let launch = Launch::from_source(&self.paths, source).await?;
        let launch = self.validate(launch).await?;
        log::debug!("订阅配置校验通过，开始应用 {name}");
        self.replace(launch, true).await?;
        log::info!("已激活订阅 {name}");
        self.refresh_profiles()?;
        self.publish(Phase::Ready, None);
        Ok(())
    }

    #[cfg(all(test, unix))]
    async fn apply(&mut self) -> Result<(), String> {
        let source = self
            .running
            .as_ref()
            .ok_or("内核尚未运行，请先激活订阅或启动内核")?
            .launch
            .source
            .clone();
        let launch = Launch::from_source(&self.paths, source).await?;
        let launch = self.validate(launch).await?;
        self.replace(launch, true).await
    }

    pub(super) fn completed(&mut self, message: String) {
        self.snapshot.information = Some(message);
        self.publish(
            if self.running.is_some() {
                Phase::Ready
            } else {
                Phase::Stopped
            },
            None,
        );
    }
    async fn validate_current(&mut self) -> Result<(), String> {
        let source = match &self.running {
            Some(running) => running.launch.source.clone(),
            None => crate::configuration::Source::load(&self.paths).await?,
        };
        let launch = Launch::from_source(&self.paths, source).await?;
        self.validate(launch).await?;
        self.completed("当前内核配置校验通过".into());
        Ok(())
    }
    async fn flush_fake_ip(&mut self) -> Result<(), String> {
        self.running
            .as_ref()
            .ok_or("内核未运行")?
            .launch
            .client
            .flush_fake_ip()
            .await?;
        self.completed("Fake-IP 缓存已清空".into());
        Ok(())
    }
    async fn update_database(
        &mut self,
        database: crate::configuration::resources::Database,
    ) -> Result<(), String> {
        use crate::configuration::resources::Database;
        use crate::storage::DirectoryKind;
        crate::bootstrap::require_core(&self.paths)?;
        let (_, key, name, file) = database.spec();
        let config: serde_yaml_ng::Value = match &self.running {
            Some(running) => serde_yaml_ng::from_str(&running.launch.composed)
                .map_err(|error| crate::logging::rejected("运行配置无效", error))?,
            None => serde_yaml_ng::Value::Mapping(
                super::Preferences::load(&self.paths)?.native().clone(),
            ),
        };
        let url = config
            .get("geox-url")
            .and_then(|urls| urls.get(key))
            .and_then(serde_yaml_ng::Value::as_str)
            .unwrap_or(database.default_url())
            .to_owned();
        let bytes = self
            .fetch_resource(
                &url,
                super::download::ARCHIVE_LIMIT,
                Some(&format!("下载 {name}")),
            )
            .await?;
        self.progress(&format!("校验 {name}"));
        let rule = database.validation_rule(&bytes)?;
        let directory = tempfile::Builder::new()
            .prefix("geo-validate-")
            .tempdir_in(self.paths.directory(DirectoryKind::Cache))
            .map_err(|error| crate::logging::diagnostic_error("无法创建资源校验目录", error))?;
        crate::storage::atomic_write(&directory.path().join(file), &bytes)
            .map_err(|error| crate::logging::diagnostic_error("无法写入资源校验文件", error))?;
        let launch = Launch::for_database_validation(
            &self.paths,
            directory.path().to_owned(),
            matches!(database, Database::GeoIp | Database::GeoSite),
            rule,
        )
        .await?;
        drop(self.validate(launch).await?);
        let destination = self.paths.directory(DirectoryKind::Core).join(file);
        let previous =
            match std::fs::symlink_metadata(&destination) {
                Ok(metadata)
                    if metadata.is_file()
                        && !metadata.file_type().is_symlink()
                        && metadata.len() <= super::download::ARCHIVE_LIMIT =>
                {
                    Some(std::fs::read(&destination).map_err(|error| {
                        crate::logging::diagnostic_error("无法保留原数据库", error)
                    })?)
                }
                Ok(_) => return Err("数据库路径或大小无效".into()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(error) => {
                    return Err(crate::logging::diagnostic_error(
                        "无法检查原数据库".into(),
                        error,
                    ));
                }
            };
        let previous_source = self
            .running
            .as_ref()
            .map(|running| running.launch.source.clone());
        crate::storage::atomic_write(&destination, &bytes)
            .map_err(|error| crate::logging::diagnostic_error("无法替换数据库", error))?;
        if let Some(source) = previous_source {
            self.progress(&format!("加载 {name}"));
            let result = async {
                let candidate = Launch::from_source(&self.paths, source.clone()).await?;
                self.apply_profile_candidate(candidate, || Ok(())).await
            }
            .await;
            if let Err(cause) = result {
                let files = match previous {
                    Some(bytes) => crate::storage::atomic_write(&destination, &bytes)
                        .map_err(crate::logging::error_message),
                    None => {
                        std::fs::remove_file(&destination).map_err(crate::logging::error_message)
                    }
                };
                let mut errors = vec![format!("{name} 加载失败：{cause}")];
                if let Err(error) = files {
                    errors.push(format!("原数据库文件恢复失败：{error}"));
                    if let Err(cleanup) = self.mark_runtime_failed().await {
                        errors.push(cleanup);
                    }
                } else {
                    let restored = async {
                        // The same candidate workflow stages the restored asset
                        // and honors a typed service RestartRequired outcome.
                        let launch = Launch::from_source(&self.paths, source).await?;
                        if self.running.is_some() {
                            self.apply_profile_candidate(launch, || Ok(())).await?;
                            self.sync_system_proxy().await
                        } else {
                            let launch = self.validate(launch).await?;
                            self.restore_running(launch).await
                        }
                    }
                    .await;
                    if let Err(error) = restored {
                        errors.push(format!("原数据库运行状态恢复失败：{error}"));
                        if let Err(cleanup) = self.mark_runtime_failed().await {
                            errors.push(cleanup);
                        }
                    }
                }
                return Err(crate::failure::join(&errors));
            }
        }
        self.snapshot.resources.refresh_files(&self.paths);
        self.completed(format!("{name} 已更新"));
        Ok(())
    }
    async fn refresh_resources(&mut self) -> Result<(), String> {
        self.resources_refreshed = std::time::Instant::now();
        self.snapshot.resources.refresh_files(&self.paths);
        self.snapshot.resources.error = None;
        if self.snapshot.phase != Phase::Ready {
            self.snapshot.resources.proxies.clear();
            self.snapshot.resources.rules.clear();
            return Ok(());
        }
        let client = self
            .running
            .as_ref()
            .ok_or("内核未运行")?
            .launch
            .client
            .clone();
        let mut errors = Vec::new();
        for kind in [super::ProviderKind::Proxies, super::ProviderKind::Rules] {
            match client.providers(kind).await {
                Ok(providers) => self.snapshot.resources.replace_providers(kind, providers),
                Err(error) => errors.push((kind.label(), error)),
            }
        }
        if !errors.is_empty() {
            let error = crate::failure::scoped(errors);
            self.snapshot.resources.error = Some(error.clone());
            return Err(error);
        }
        if self.resource_error.is_some() && self.snapshot.error == self.resource_error {
            self.snapshot.error = None;
            self.snapshot.error_logged = false;
        }
        self.resource_error = None;
        Ok(())
    }
    async fn update_providers(
        &mut self,
        kind: super::ProviderKind,
        name: Option<String>,
        generation: u64,
    ) -> Result<(), String> {
        if generation != self.snapshot.generation {
            return Err("内核已变更，请刷新资源列表".into());
        }
        if self.snapshot.phase != Phase::Ready {
            return Err("内核未就绪".into());
        }
        let client = self
            .running
            .as_ref()
            .ok_or("内核未运行")?
            .launch
            .client
            .clone();
        let providers = client.providers(kind).await?;
        self.snapshot.resources.replace_providers(kind, providers);
        let selected: Vec<_> = self
            .snapshot
            .resources
            .providers(kind)
            .iter()
            .filter(|provider| name.as_ref().is_none_or(|name| name == provider.name()))
            .collect();
        if name.is_some() && selected.is_empty() {
            return Err("资源集合已变更，请刷新列表".into());
        }
        if selected.iter().any(|provider| provider.uncertain()) {
            return Err("上次更新结果待确认，请重启内核后重试".into());
        }
        let names: Vec<_> = selected
            .into_iter()
            .filter(|provider| provider.can_update())
            .map(|provider| provider.name().to_owned())
            .collect();
        if names.is_empty() {
            return Err("没有可更新的资源集合".into());
        }
        let mut failed = Vec::new();
        let mut completed = 0;
        for (index, name) in names.iter().enumerate() {
            self.progress(&format!(
                "更新{} · {name}（{}/{}）",
                kind.label(),
                index + 1,
                names.len()
            ));
            match client.update_provider(kind, name).await {
                Ok(()) => completed += 1,
                Err(error) => {
                    if !error.contains("返回 HTTP") {
                        self.snapshot.resources.mark_uncertain(kind, name);
                    }
                    failed.push((name.as_str(), error));
                }
            }
        }
        let refreshed = self.refresh_resources().await;
        self.provider_sync_identity = None;
        let synced = self.sync_provider_cache().await;
        if let Err(error) = synced {
            failed.push(("缓存同步", error));
        }
        if !failed.is_empty() {
            return Err(format!(
                "{}更新 {} 项，失败 {} 项：{}{}",
                kind.label(),
                completed,
                failed.len(),
                crate::failure::scoped(failed.iter().cloned()),
                if refreshed.is_err() {
                    "；列表刷新失败"
                } else {
                    ""
                }
            ));
        }
        if let Err(error) = refreshed {
            return Err(format!("{}已更新，列表刷新失败：{error}", kind.label()));
        }
        self.completed(format!("{}已更新 {} 项", kind.label(), completed));
        Ok(())
    }
    async fn update_geo(&mut self) -> Result<(), String> {
        if self.geo_unknown {
            return Err("上次 GeoData 更新结果待确认，请重启内核后再更新".into());
        }
        let client = self
            .running
            .as_ref()
            .ok_or("内核未运行")?
            .launch
            .client
            .clone();
        self.geo_unknown = true;
        self.progress("更新 Geo 数据");
        client.update_geo().await?;
        self.geo_unknown = false;
        self.sync_service_geo()
            .await
            .map_err(|error| format!("GeoData 已在内核更新；应用数据库同步失败：{error}"))?;
        self.snapshot.resources.refresh_files(&self.paths);
        self.completed("GeoData 已更新".into());
        Ok(())
    }
    async fn sync_service_geo(&mut self) -> Result<(), String> {
        if let Some(Running {
            child: Process::Service(session),
            ..
        }) = &self.running
            && session.sync_geo(&self.paths).await? > 0
        {
            self.snapshot.resources.refresh_files(&self.paths);
        }
        Ok(())
    }
    async fn fetch(&mut self, url: &str, limit: u64) -> Result<Vec<u8>, String> {
        self.fetch_resource(url, limit, None).await
    }
    async fn fetch_resource(
        &mut self,
        url: &str,
        limit: u64,
        label: Option<&str>,
    ) -> Result<Vec<u8>, String> {
        if self.transfer.is_some() {
            return Err("上一次下载任务尚未清理".into());
        }
        self.progress(label.unwrap_or(if limit == super::download::ARCHIVE_LIMIT {
            "下载 Mihomo 内核"
        } else {
            "获取内核版本信息"
        }));
        self.transfer = Some(if label.is_some() {
            super::download::Transfer::resource(&self.http, &self.paths, url, limit)?
        } else {
            super::download::Transfer::start(&self.http, &self.paths, url, limit)?
        });
        let snapshot = &mut self.snapshot;
        let updates = &self.updates;
        let observer = &self.observer;
        let result = self
            .transfer
            .as_mut()
            .ok_or("下载任务已失效")?
            .finish(|received, total| {
                if let Some(progress) = &mut snapshot.progress {
                    progress.received = received;
                    progress.total = total;
                }
                snapshot.revision = snapshot.revision.saturating_add(1);
                Self::send_snapshot(snapshot, updates, observer);
            })
            .await;
        self.transfer = None;
        result
    }
    async fn resolve_release(
        &mut self,
        selection: &super::ReleaseSelection,
    ) -> Result<super::release::Asset, String> {
        let version = match selection {
            super::ReleaseSelection::Specific(version) => version.clone(),
            _ => String::from_utf8(
                self.fetch(selection.version_url().ok_or("发行通道无效")?, 1024)
                    .await?,
            )
            .map_err(|error| crate::logging::rejected("版本号不是 UTF-8", error))?
            .trim()
            .to_owned(),
        };
        selection.asset(&version)
    }
    async fn check_update(&mut self, selection: super::ReleaseSelection) -> Result<(), String> {
        let asset = self.resolve_release(&selection).await?;
        let current = self.snapshot.version.as_deref();
        self.completed(if current == Some(asset.version.as_str()) {
            format!("{} 已是当前版本：{}", selection.label(), asset.version)
        } else {
            format!(
                "{} 可用版本：{}；点击切换并重启安装",
                selection.label(),
                asset.version
            )
        });
        Ok(())
    }
    async fn versions(&mut self, refresh: bool) -> Result<(), String> {
        if !refresh
            && self
                .versions_cached
                .is_some_and(|time| time.elapsed() < Duration::from_secs(300))
        {
            self.completed("版本列表已就绪".into());
            return Ok(());
        }
        let bytes = self
            .fetch(
                "https://api.github.com/repos/MetaCubeX/mihomo/tags?per_page=100",
                1024 * 1024,
            )
            .await?;
        let tags: Vec<super::release::Tag> = serde_json::from_slice(&bytes)
            .map_err(|error| crate::logging::rejected("官方版本列表格式无效", error))?;
        let mut versions = Vec::new();
        for tag in tags {
            if super::release::normalize(&tag.name).is_ok() && !versions.contains(&tag.name) {
                versions.push(tag.name);
            }
        }
        if versions.is_empty() {
            return Err("官方未返回可用版本".into());
        }
        self.snapshot.versions = versions;
        self.versions_cached = Some(std::time::Instant::now());
        self.completed("官方版本列表已更新".into());
        Ok(())
    }
    async fn install(&mut self, selection: super::ReleaseSelection) -> Result<(), String> {
        let asset = self.resolve_release(&selection).await?;
        let bytes = self
            .fetch(&asset.url, super::download::ARCHIVE_LIMIT)
            .await?;
        self.progress("解包并校验内核");
        let directory = tempfile::Builder::new()
            .prefix("core-install-")
            .tempdir_in(self.paths.directory(crate::storage::DirectoryKind::Cache))
            .map_err(|error| crate::logging::diagnostic_error("无法创建内核安装暂存目录", error))?;
        let executable = directory.path().join(crate::bootstrap::core_name());
        self.staging = Some(directory);
        let unpacked = tokio::task::spawn_blocking(move || {
            if asset.zip {
                super::release::unpack_zip(&bytes)
            } else {
                super::release::unpack_gzip(&bytes)
            }
        })
        .await
        .map_err(|error| crate::logging::diagnostic_error("内核解包任务异常退出", error))??;
        crate::storage::atomic_write(&executable, &unpacked)
            .map_err(|error| crate::logging::diagnostic_error("无法写入暂存内核", error))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).map_err(
                |error| crate::logging::diagnostic_error("无法设置新内核执行权限", error),
            )?;
        }
        let source = match &self.running {
            Some(running) => running.launch.source.clone(),
            None => crate::configuration::Source::load(&self.paths).await?,
        };
        let launch = Launch::for_install(&self.paths, source, executable).await?;
        let mut launch = self.validate(launch).await?;
        self.recovery = Some(super::install::Recovery::begin(&self.paths)?);
        self.upgrade_previous = self.stop_owned().await?;
        let managed = self
            .paths
            .directory(crate::storage::DirectoryKind::Core)
            .join(crate::bootstrap::core_name());
        let mut service_publication_attempted = false;
        let result = async {
            crate::storage::atomic_write(&managed, &unpacked)
                .map_err(|error| crate::logging::diagnostic_error("无法替换内核文件", error))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                std::fs::set_permissions(&managed, std::fs::Permissions::from_mode(0o700))
                    .map_err(|error| {
                        crate::logging::diagnostic_error("无法设置内核执行权限", error)
                    })?;
            }
            launch.force_service = (launch.privileged_network()?
                && super::privileged::tun_service_required().await?)
                || self
                    .upgrade_previous
                    .as_ref()
                    .is_some_and(|previous| previous.force_service);
            if launch.force_service {
                // A missing acknowledgement does not prove privileged publication
                // did not commit. Restore the approved copy on either outcome.
                service_publication_attempted = true;
                let warnings = super::privileged::publish_core(&self.paths).await?;
                if !warnings.is_empty() {
                    self.runtime_warning = Some(
                        warnings
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join("；"),
                    );
                }
            }
            launch.use_executable(managed);
            self.start_prepared(launch).await?;
            if self.snapshot.version.as_deref() != Some(asset.version.as_str()) {
                return Err("新内核回读版本与下载版本不一致".into());
            }
            let previous = super::Preferences::load(&self.paths)?;
            let mut values = previous.values();
            values.insert("CoreReleaseIndex".into(), selection.label().into());
            if let super::ReleaseSelection::Specific(version) = &selection {
                values.insert("CoreSpecificVersion".into(), version.clone());
            }
            let preferences = super::Preferences::from_values(&values, Some(&previous))?;
            preferences.save(&self.paths)?;
            let running = self.running.as_ref().ok_or("新内核已退出")?;
            running.launch.source.commit(&self.paths)?;
            self.recovery.as_mut().ok_or("更新恢复记录丢失")?.commit()?;
            self.recovery = None;
            self.snapshot.preferences = Some(preferences);
            Ok::<_, String>(())
        }
        .await;
        match result {
            Ok(()) => {
                self.upgrade_previous = None;
                self.staging = None;
                self.snapshot.information = Some(format!(
                    "{} 内核已安装并运行：{}",
                    selection.label(),
                    asset.version
                ));
                self.finish_start().await
            }
            Err(cause) => {
                if let Err(error) = self.stop_owned().await {
                    return Err(format!("{cause}；新内核清理失败：{error}；恢复材料已保留"));
                }
                if let Some(recovery) = self.recovery.as_ref() {
                    recovery
                        .restore()
                        .map_err(|error| format!("{cause}；旧内核文件恢复失败：{error}"))?;
                    self.recovery = None;
                }
                if service_publication_attempted {
                    super::privileged::publish_core(&self.paths)
                        .await
                        .map_err(|error| format!("{cause}；受保护内核恢复失败：{error}"))?;
                }
                self.snapshot.preferences = super::Preferences::load(&self.paths).ok();
                self.staging = None;
                if let Some(previous) = self.upgrade_previous.take() {
                    match self.restore_running(previous).await {
                        Ok(()) => Err(format!("{cause}；旧内核已恢复就绪，系统代理恢复已确认")),
                        Err(error) => Err(format!("{cause}；{error}")),
                    }
                } else {
                    Err(cause)
                }
            }
        }
    }

    async fn change_tunnel(
        &mut self,
        change: crate::configuration::tunnels::Change,
    ) -> Result<(), String> {
        let values = super::Preferences::load(&self.paths)?.values();
        let entries = crate::configuration::tunnels::parse(
            values.get("Tunnels").map(String::as_str).unwrap_or("[]"),
        )?;
        let entries = crate::configuration::tunnels::change(entries, change)?;
        let yaml = serde_yaml_ng::to_string(&entries)
            .map_err(|error| crate::logging::diagnostic_error("无法编码隧道配置", error))?;
        self.patch(crate::storage::Values::from([("Tunnels".into(), yaml)]))
            .await
    }
    async fn save_settings(
        &mut self,
        kind: crate::preferences::SettingsKind,
        patch: crate::storage::Values,
    ) -> Result<(), String> {
        use crate::preferences::{self, SettingsKind};
        if kind == SettingsKind::General && patch.contains_key("AutoRun") {
            self.finish_autostart_reconcile().await;
        }
        if matches!(
            kind,
            SettingsKind::Core | SettingsKind::Resources | SettingsKind::Tun
        ) {
            return self.patch(patch).await;
        }
        let repository = crate::storage::Repository::open(self.paths.clone())
            .map_err(|error| crate::logging::diagnostic_error("无法读取设置存储", error))?;
        let namespace = crate::storage::Namespace::parse(kind.id())
            .map_err(|error| crate::logging::rejected("设置名称无效", error))?;
        let previous =
            preferences::values(&repository, kind).map_err(crate::logging::error_message)?;
        if kind == SettingsKind::SysProxy {
            return self.save_system_proxy(&repository, &previous, patch).await;
        }
        let enable_key = match kind {
            SettingsKind::Dns => "DnsOverrideEnabled",
            SettingsKind::Sniffer => "SnifferOverrideEnabled",
            _ => "",
        };
        if self.running.is_some()
            && patch.get(enable_key).is_some_and(|value| value == "true")
            && previous.get(enable_key).is_none_or(|value| value != "true")
        {
            crate::bootstrap::require_core(&self.paths)?;
        }
        let mut desired = previous.clone();
        let native_patch = patch.clone();
        desired.extend(preferences::choices::encode(patch));
        if let Some(key) = preferences::native::key(kind) {
            let root = if let Some(text) = native_patch.get(key) {
                serde_yaml_ng::from_str(text)
                    .map_err(|error| crate::logging::rejected("原生配置无效".to_owned(), error))?
            } else {
                let root = previous
                    .get(key)
                    .map(|text| {
                        serde_yaml_ng::from_str(text).map_err(|error| {
                            crate::logging::rejected("原生配置无效".to_owned(), error)
                        })
                    })
                    .unwrap_or_else(|| preferences::native::initial(kind))?;
                preferences::native::patch(kind, &root, &native_patch)?
            };
            let enabled = desired
                .get(preferences::native::flag(kind))
                .is_some_and(|value| value == "true");
            desired = preferences::native::project(kind, &root, enabled)?;
        }

        if matches!(kind, SettingsKind::Dns | SettingsKind::Sniffer) {
            crate::configuration::flow::validate_settings(kind, &desired)?;
            let candidate = if let Some(running) = &self.running {
                Some(
                    Launch::with_flow(
                        &self.paths,
                        running.launch.source.clone(),
                        kind,
                        desired.clone(),
                    )
                    .await?,
                )
            } else {
                None
            };
            let saved = desired.clone();
            let write_namespace = namespace.clone();
            let commit = || {
                repository
                    .save(&write_namespace, &saved)
                    .map_err(crate::logging::error_message)
            };
            let result = if let Some(candidate) = candidate {
                self.apply_profile_candidate(candidate, commit).await
            } else {
                commit()
            };
            if let Err(error) = result {
                let restored = repository.save(&namespace, &previous);
                return Err(match restored {
                    Ok(()) => error,
                    Err(recovery) => format!("{error}；设置恢复失败：{recovery}"),
                });
            }
        } else {
            preferences::validate(kind, &desired)?;
            let autostart = kind == SettingsKind::General && native_patch.contains_key("AutoRun");
            let previous_autostart = if autostart {
                let actual = crate::desktop::autostart::checkpoint()?;
                if let Err(cause) = crate::desktop::autostart::apply(
                    desired.get("AutoRun").is_some_and(|value| value == "true"),
                ) {
                    let failure = match actual.restore() {
                        Ok(()) => cause,
                        Err(recovery) => format!("{cause}；自启动恢复失败：{recovery}"),
                    };
                    self.snapshot.autostart = Some(crate::desktop::autostart::enabled());
                    return Err(failure);
                }
                Some(actual)
            } else {
                None
            };
            if let Err(error) = repository.save(&namespace, &desired) {
                let failure = if let Some(actual) = previous_autostart {
                    match actual.restore() {
                        Ok(()) => error.to_string(),
                        Err(recovery) => format!("{error}；自启动恢复失败：{recovery}"),
                    }
                } else {
                    error.to_string()
                };
                if autostart {
                    self.snapshot.autostart = Some(crate::desktop::autostart::enabled());
                }
                return Err(failure);
            }
        }
        if kind == SettingsKind::General && native_patch.contains_key("AutoRun") {
            self.snapshot.autostart = Some(crate::desktop::autostart::enabled());
        }
        if kind == SettingsKind::General {
            self.logs.reload();
        }
        self.snapshot
            .settings
            .insert(kind.id().into(), desired.clone());
        Ok(())
    }
    async fn patch(&mut self, patch: crate::storage::Values) -> Result<(), String> {
        let previous = super::Preferences::load(&self.paths)?;
        let mut values = previous.values();
        if patch.contains_key("WebUiConfigured") {
            values.retain(|key, _| !key.starts_with("WebUi."));
        }
        values.extend(patch);
        self.configure(super::Preferences::from_values(&values, Some(&previous))?)
            .await
    }
    async fn restore_running(&mut self, launch: Launch) -> Result<(), String> {
        self.start_prepared(launch)
            .await
            .map_err(|error| format!("原内核恢复启动失败：{error}"))?;
        self.finish_start().await
    }

    async fn finish_start(&mut self) -> Result<(), String> {
        // The proxy owner needs a verified core. Publish to the UI and start
        // runtime monitoring only once proxy reconciliation has finished.
        self.snapshot.phase = Phase::Ready;
        let result = self.sync_system_proxy().await;
        self.publish(Phase::Ready, None);
        result
    }

    async fn platform_action(&mut self, action: super::privileged::Action) -> Result<(), String> {
        use super::privileged::Action;
        let sidecar = matches!(action, Action::Uninstall);
        let previous_preferences = super::Preferences::load(&self.paths)?;
        let mut desired = previous_preferences.clone();
        let mut replacement = None;
        if sidecar {
            let mut values = desired.values();
            values.insert("IsTunEnabled".into(), "false".into());
            desired = super::Preferences::from_values(&values, Some(&previous_preferences))?;
            if let Some(running) = &self.running {
                let mut launch = Launch::with_preferences(
                    &self.paths,
                    running.launch.source.clone(),
                    desired.clone(),
                )
                .await?;
                launch.force_service = false;
                if launch.privileged_network()? {
                    return Err("当前 TProxy／路由标记仍需服务权限，请先关闭对应设置".into());
                }
                replacement = Some(self.validate(launch).await?);
            }
        }
        let previous = self.stop_owned().await?;
        self.snapshot.tun = Some(false);
        self.snapshot.service_mode = false;
        let operation = match &action {
            Action::Uninstall => super::privileged::uninstall().await.map(|()| Vec::new()),
            _ => super::privileged::manage(&self.paths).await,
        };
        self.snapshot.service_state = super::privileged::probe().await;
        if let Ok(warnings) = &operation
            && !warnings.is_empty()
        {
            self.runtime_warning = Some(
                warnings
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("；"),
            );
        }
        if let Err(cause) = operation {
            let restored = if let Some(previous) = previous {
                self.restore_running(previous).await
            } else {
                self.publish(Phase::Stopped, None);
                Ok(())
            };
            return Err(match restored {
                Ok(()) => cause,
                Err(error) => format!("{cause}；{error}"),
            });
        }
        let uninstalled = matches!(action, Action::Uninstall);
        // Uninstall is already committed outside this process. Record the now
        // necessary TUN-off intent before attempting a sidecar; never claim the
        // removed service was restored if a later step fails.
        if uninstalled {
            desired.save(&self.paths).map_err(|error| {
                format!("服务已卸载；关闭虚拟网卡的设置保存失败：{error}；内核保持停止")
            })?;
            self.snapshot.preferences = Some(desired.clone());
        }
        let result = async {
            let resume = if sidecar {
                replacement
            } else if let Some(previous) = &previous {
                let mut candidate = Launch::with_preferences(
                    &self.paths,
                    previous.source.clone(),
                    previous_preferences.clone(),
                )
                .await?;
                candidate.force_service = true;
                Some(self.validate(candidate).await?)
            } else {
                None
            };
            if let Some(launch) = resume {
                self.start_prepared(launch).await?;
            }
            if sidecar && !uninstalled {
                desired.save(&self.paths)?;
                self.snapshot.preferences = Some(desired.clone());
            }
            Ok::<(), String>(())
        }
        .await;
        if let Err(cause) = result {
            if uninstalled {
                return Err(format!(
                    "服务已卸载，虚拟网卡关闭设置已保存；子进程恢复失败：{cause}；未恢复已卸载服务"
                ));
            }
            // The installed service may remain, but a failed transition must
            // release its candidate core before restoring the previous owner.
            if let Err(cleanup) = self.stop_owned().await {
                return Err(format!(
                    "服务操作已完成；{cause}；新内核清理失败：{cleanup}；未重复启动原内核"
                ));
            }
            let mut errors = vec![format!("服务操作已完成；{cause}")];
            if sidecar && let Err(error) = previous_preferences.save(&self.paths) {
                errors.push(format!("原设置恢复失败：{error}"));
            }
            self.snapshot.preferences = super::Preferences::load(&self.paths).ok();
            if let Some(previous) = previous {
                if let Err(error) = self.restore_running(previous).await {
                    errors.push(error);
                }
            } else {
                self.publish(Phase::Stopped, None);
            }
            return Err(crate::failure::join(&errors));
        }
        if self.running.is_some() {
            self.finish_start().await
        } else {
            self.publish(Phase::Stopped, None);
            Ok(())
        }
    }
    async fn configure(&mut self, desired: super::Preferences) -> Result<(), String> {
        let previous = super::Preferences::load(&self.paths)?;
        let enabling = desired
            .native()
            .get("tun")
            .and_then(|tun| tun.get("enable"))
            .and_then(serde_yaml_ng::Value::as_bool)
            == Some(true)
            || (cfg!(target_os = "linux")
                && desired
                    .native()
                    .get("tproxy-port")
                    .and_then(serde_yaml_ng::Value::as_u64)
                    .is_some_and(|port| port > 0));
        let use_service = if enabling && self.running.is_some() {
            crate::bootstrap::require_core(&self.paths)?;
            match super::privileged::tun_service_required().await {
                Ok(required) => required,
                Err(error) => {
                    self.snapshot.service_state = super::privileged::probe().await;
                    self.snapshot.recovery = Some(super::Recovery::TunService);
                    return Err(error);
                }
            }
        } else {
            false
        };
        let restart = ["external-controller", "external-controller-cors", "secret"]
            .iter()
            .any(|key| previous.native().get(*key) != desired.native().get(*key));
        if self.running.is_some()
            && (restart
                || (use_service
                    && self
                        .running
                        .as_ref()
                        .is_some_and(|running| matches!(running.child, Process::Local(_)))))
        {
            let source = self
                .running
                .as_ref()
                .ok_or("内核未运行")?
                .launch
                .source
                .clone();
            let launch = Launch::with_preferences(&self.paths, source, desired.clone()).await?;
            let launch = self.validate(launch).await?;
            let paths = self.paths.clone();
            let saved = desired.clone();
            self.replace_committing(launch, move || saved.save(&paths))
                .await?;
            self.snapshot.preferences = Some(desired);
            self.publish(Phase::Ready, None);
            return Ok(());
        }
        if self.running.is_some() && previous.native() != desired.native() && !restart {
            return self.configure_hot(previous, desired).await;
        }
        desired.save(&self.paths)?;
        if let Some(settings) = self.running.as_ref().and_then(|r| r.log_settings.as_ref()) {
            let redactions = settings.borrow().0.clone();
            settings.send_replace((redactions, desired.log_limits()));
        }
        self.snapshot.preferences = Some(desired);
        self.publish(
            if self.running.is_some() {
                Phase::Ready
            } else {
                Phase::Stopped
            },
            None,
        );
        Ok(())
    }
    pub(super) async fn prepare_reload(&self, launch: &Launch) -> Result<Option<String>, String> {
        let running = self.running.as_ref().ok_or("内核未运行")?;
        if let Process::Service(session) = &running.child {
            match session.stage(launch).await? {
                suki_service::StageRuntimeOutcome::Staged { config_path } => Ok(Some(config_path)),
                suki_service::StageRuntimeOutcome::RestartRequired { .. } => Ok(None),
            }
        } else {
            Ok(Some(String::new()))
        }
    }
    pub(super) async fn reload_launch(&self, launch: &Launch, yaml: &str) -> Result<(), String> {
        let path = self
            .prepare_reload(launch)
            .await?
            .ok_or("服务运行目录需要重建")?;
        self.reload_prepared(&path, yaml).await
    }
    pub(super) async fn reload_prepared(&self, path: &str, yaml: &str) -> Result<(), String> {
        let running = self.running.as_ref().ok_or("内核未运行")?;
        if path.is_empty() {
            running.launch.client.reload(yaml).await
        } else {
            running.launch.client.reload_file(path).await
        }
    }
    async fn configure_hot(
        &mut self,
        previous: super::Preferences,
        desired: super::Preferences,
    ) -> Result<(), String> {
        super::port::probe_tunnels(&previous, &desired)?;
        let running = self.running.as_ref().ok_or("内核尚未运行")?;
        let source = running.launch.source.clone();
        let client = running.launch.client.clone();
        let old_yaml = running.launch.yaml().await?;
        let old_expected: serde_yaml_ng::Value = serde_yaml_ng::from_str(&running.launch.composed)
            .map_err(|error| crate::logging::rejected("旧配置无效", error))?;
        let mut candidate = Launch::with_preferences(&self.paths, source, desired.clone()).await?;
        candidate
            .reuse_control(&self.running.as_ref().ok_or("内核尚未运行")?.launch)
            .await?;
        let candidate = self.validate(candidate).await?;
        let yaml = candidate.yaml().await?;
        let reload = match self.prepare_reload(&candidate).await? {
            Some(path) => path,
            None => {
                let paths = self.paths.clone();
                let saved = desired.clone();
                self.replace_committing(candidate, move || saved.save(&paths))
                    .await?;
                self.snapshot.preferences = Some(desired);
                return Ok(());
            }
        };
        let expected: serde_yaml_ng::Value = serde_yaml_ng::from_str(&candidate.composed)
            .map_err(|error| crate::logging::rejected("候选配置无效", error))?;
        if let Some(settings) = self.running.as_ref().and_then(|r| r.log_settings.as_ref()) {
            let mut redactions = settings.borrow().0.clone();
            redactions.extend(candidate.redactions());
            settings.send_replace((redactions, desired.log_limits()));
        }
        self.invalidate_monitor();
        let result = async {
            self.reload_prepared(&reload, &yaml).await?;
            self.snapshot.tun = Some(
                client
                    .wait_configuration_ready(&expected, super::client::CONFIGURATION_READY_TIMEOUT)
                    .await?,
            );
            desired.save(&self.paths)?;
            // Persist the source/config pair only after the API accepts the candidate.
            candidate.source.commit(&self.paths)?;
            self.running
                .as_mut()
                .ok_or("热更新期间内核已停止")?
                .launch
                .commit_hot(&candidate, &yaml)?;
            Ok::<(), String>(())
        }
        .await;
        if let Err(cause) = result {
            if let Some(settings) = self.running.as_ref().and_then(|r| r.log_settings.as_ref()) {
                let redactions = settings.borrow().0.clone();
                settings.send_replace((redactions, previous.log_limits()));
            }
            let files = previous.save(&self.paths);
            let restored: Result<(), String> = async {
                self.reload_launch(
                    &self.running.as_ref().ok_or("旧内核不存在")?.launch,
                    &old_yaml,
                )
                .await?;
                self.snapshot.tun = Some(
                    client
                        .wait_configuration_ready(
                            &old_expected,
                            super::client::CONFIGURATION_READY_TIMEOUT,
                        )
                        .await?,
                );
                Ok(())
            }
            .await;
            let record = self
                .running
                .as_ref()
                .ok_or_else(|| "旧内核不存在".to_owned())
                .and_then(|r| r.launch.source.commit(&self.paths));
            self.snapshot.preferences = Some(previous);
            let mut failures = vec![("应用设置", cause)];
            if let Err(error) = files {
                failures.push(("恢复旧设置", error));
            }
            if let Err(error) = restored {
                failures.push(("恢复旧内核配置", error));
                if let Err(cleanup) = self.mark_runtime_failed().await {
                    failures.push(("清理内核", cleanup));
                }
            }
            if let Err(error) = record {
                failures.push(("恢复来源", error));
            }
            return Err(crate::failure::scoped(failures));
        }
        self.snapshot.preferences = Some(desired);
        if self.resources_requested {
            let _ = self.refresh_resources().await;
        }
        self.publish(Phase::Ready, None);
        Ok(())
    }

    async fn replace(&mut self, launch: Launch, persist: bool) -> Result<(), String> {
        let selection = launch.source.profile().map(|profile| profile.id());
        let paths = self.paths.clone();
        self.replace_committing(launch, move || {
            if persist {
                crate::configuration::select_profile(&paths, selection)
            } else {
                Ok(())
            }
        })
        .await
    }
    pub(super) async fn replace_committing(
        &mut self,
        mut launch: Launch,
        commit: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        launch.force_service |= self
            .running
            .as_ref()
            .is_some_and(|running| matches!(running.child, Process::Service(_)));
        let previous = self.stop_owned().await?;
        let started = self.start_prepared(launch).await;
        log::debug!("内核启动阶段结束，开始提交配置选择");
        let result = started.and_then(|()| commit());
        match result {
            Ok(()) => {
                log::debug!("配置选择已提交");
                let proxy_started = Instant::now();
                let proxy = self.finish_start().await;
                log::debug!(
                    "内核替换后系统代理协调结束，耗时 {} ms，成功 {}",
                    proxy_started.elapsed().as_millis(),
                    proxy.is_ok()
                );
                if let Err(error) = proxy {
                    self.runtime_warning = Some(match self.runtime_warning.take() {
                        Some(previous) => format!("{previous}；{error}"),
                        None => error,
                    });
                }
                Ok(())
            }
            Err(cause) => {
                if self.running.is_some()
                    && let Err(cleanup) = self.stop_owned().await
                {
                    return Err(format!(
                        "{cause}；替换进程清理失败：{cleanup}；未重复启动旧内核"
                    ));
                }
                if self.running.is_some() {
                    return Err(format!("{cause}；替换进程未清理，未重复启动旧内核"));
                }
                if let Some(previous) = previous {
                    match self.restore_running(previous).await {
                        Ok(()) => Err(format!(
                            "{cause}；已确认旧配置内核恢复就绪，系统代理恢复已确认"
                        )),
                        Err(recovery) => Err(format!("{cause}；{recovery}")),
                    }
                } else {
                    Err(cause)
                }
            }
        }
    }

    async fn start(&mut self) -> Result<(), String> {
        if self.running.is_some() {
            if self.snapshot.phase == Phase::Ready {
                self.publish(Phase::Ready, None);
                return Ok(());
            }
            self.stop_owned().await?;
        }
        let repository = crate::storage::Repository::open(self.paths.clone())
            .map_err(crate::logging::error_message)?;
        crate::preferences::initialize(&repository).map_err(crate::logging::error_message)?;
        self.snapshot.preferences = Some(super::Preferences::load(&self.paths)?);
        self.publish(Phase::Starting, None);
        let preparation_started = Instant::now();
        let launch = Launch::prepare(&self.paths).await;
        log::debug!(
            "启动配置合成结束，耗时 {} ms，成功 {}",
            preparation_started.elapsed().as_millis(),
            launch.is_ok()
        );
        let launch = launch?;
        self.snapshot.startup_groups = Some(launch.startup_groups()?);
        self.publish(Phase::Starting, None);
        #[cfg(not(test))]
        let launch = {
            let mut launch = launch;
            let service_started = Instant::now();
            let service = super::privileged::ready_for_start(&self.paths).await;
            log::debug!(
                "启动服务归属检查结束，耗时 {} ms，成功 {}",
                service_started.elapsed().as_millis(),
                service.is_ok()
            );
            launch.force_service = service?;
            launch
        };
        let validation_started = Instant::now();
        let launch = self.validate(launch).await;
        log::debug!(
            "启动配置校验结束，耗时 {} ms，成功 {}",
            validation_started.elapsed().as_millis(),
            launch.is_ok()
        );
        let launch = launch?;
        self.replace(launch, true).await
    }

    /// Startup is strict: never change requested ports or substitute a profile.
    async fn startup(&mut self) -> Result<(), String> {
        let startup_started = Instant::now();
        #[cfg(not(test))]
        {
            let paths = self.paths.clone();
            self.autostart_reconcile = Some(tokio::task::spawn_blocking(move || {
                Self::reconcile_autostart(&paths)
            }));
        }
        #[cfg(test)]
        {
            // The test platform adapter is thread-local and performs no system calls.
            let result = Self::reconcile_autostart(&self.paths);
            self.record_autostart_reconcile(Ok(result));
        }
        #[cfg(not(test))]
        {
            let tun_requested = self
                .snapshot
                .preferences
                .as_ref()
                .ok_or("内核设置尚未加载")?
                .values()
                .get("IsTunEnabled")
                .is_some_and(|value| value == "true");
            let service_started = Instant::now();
            self.snapshot.service_state = super::privileged::probe_startup(tun_requested).await;
            log::debug!(
                "启动服务探测结束，耗时 {} ms，状态 {}",
                service_started.elapsed().as_millis(),
                self.snapshot.service_state.label()
            );
            if tun_requested
                && let super::privileged::State::VersionMismatch(actual) =
                    &self.snapshot.service_state
            {
                self.snapshot.recovery = Some(super::Recovery::TunService);
                return Err(format!(
                    "{}（当前 {actual}，需要 {}）",
                    super::privileged::UPDATE_REQUIRED,
                    suki_service::VERSION
                ));
            }
            if let super::privileged::State::Rejected(reason) = &self.snapshot.service_state {
                return Err(reason.clone());
            }
        }
        let script_started = Instant::now();
        let script = crate::desktop::startup_script(&self.paths).await;
        log::debug!(
            "启动脚本阶段结束，耗时 {} ms，成功 {}",
            script_started.elapsed().as_millis(),
            script.is_ok()
        );
        if let Err(error) = script {
            self.runtime_warning = Some(match self.runtime_warning.take() {
                Some(previous) => format!("{previous}；{error}"),
                None => error,
            });
        }
        let started = self.start().await;
        log::debug!(
            "启动内核工作流结束，累计耗时 {} ms，成功 {}",
            startup_started.elapsed().as_millis(),
            started.is_ok()
        );
        started
    }

    fn reconcile_autostart(paths: &AppPaths) -> Result<bool, String> {
        let started = Instant::now();
        let result = (|| {
            let repository = crate::storage::Repository::open(paths.clone())
                .map_err(crate::logging::error_message)?;
            let settings =
                crate::preferences::values(&repository, crate::preferences::SettingsKind::General)
                    .map_err(crate::logging::error_message)?;
            let desired = settings.get("AutoRun").is_some_and(|value| value == "true");
            if crate::desktop::autostart::enabled()? != desired {
                // apply already verifies the OS state after registration.
                crate::desktop::autostart::apply(desired)?;
            }
            Ok(desired)
        })();
        log::debug!(
            "后台自启动状态协调结束，耗时 {} ms，成功 {}",
            started.elapsed().as_millis(),
            result.is_ok()
        );
        result
    }

    fn record_autostart_reconcile(
        &mut self,
        result: Result<Result<bool, String>, tokio::task::JoinError>,
    ) {
        let actual = result.unwrap_or_else(|error| Err(format!("自启动状态协调任务异常：{error}")));
        if let Err(error) = &actual {
            self.runtime_warning = Some(match self.runtime_warning.take() {
                Some(previous) => format!("{previous}；{error}"),
                None => error.clone(),
            });
        }
        self.snapshot.autostart = Some(actual);
    }

    async fn finish_autostart_reconcile(&mut self) {
        if let Some(task) = self.autostart_reconcile.as_mut() {
            let result = task.await;
            self.autostart_reconcile = None;
            self.record_autostart_reconcile(result);
        }
    }

    async fn start_prepared(&mut self, mut launch: Launch) -> Result<(), String> {
        let process_started = Instant::now();
        let log_cursor = self.logs.since(0).last().map_or(0, |record| record.id);
        self.snapshot.proxy_names.clear();
        self.snapshot.resources = super::Resources::default();
        self.snapshot.generation = self
            .snapshot
            .generation
            .checked_add(1)
            .ok_or("内核代次已耗尽")?;
        if self.snapshot.startup_groups.is_none() {
            self.snapshot.startup_groups = Some(launch.startup_groups()?);
        }
        self.publish(Phase::Starting, None);
        let limits = super::Preferences::load(&self.paths)?.log_limits();
        let (child, pipe_suppressed, output, log_settings, lifetime, execution) = if launch
            .force_service
            || (launch.privileged_network()? && super::privileged::tun_service_required().await?)
        {
            launch.force_service = true;
            let session = super::privileged::Session::start(&self.paths, &mut launch).await?;
            let (sender, _) = watch::channel((launch.redactions(), limits));
            (
                Process::Service(session),
                Default::default(),
                None,
                Some(sender),
                None,
                None,
            )
        } else {
            #[cfg(not(test))]
            let execution = Some(
                suki_service::execution::CoreExecutionGuard::acquire()
                    .map_err(crate::logging::error_message)?,
            );
            #[cfg(test)]
            let execution = None;
            let mut child = launch
                .command(false)
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .map_err(|error| {
                    log::error!(
                        "启动 Mihomo 进程失败：{}",
                        crate::logging::error_chain(&error)
                    );
                    format!("无法启动 Mihomo：{}", error.kind())
                })?;
            let pipe_suppressed = Default::default();
            let captured = match (child.stdout.take(), child.stderr.take()) {
                (Some(stdout), Some(stderr)) => Some(super::output::capture(
                    self.paths.clone(),
                    self.logs.clone(),
                    stdout,
                    stderr,
                    launch.redactions(),
                    limits,
                    Arc::clone(&pipe_suppressed),
                )),
                _ => None,
            };
            let (output, log_settings) = captured.map_or((None, None), |(task, settings)| {
                (Some(task), Some(settings))
            });
            let lifetime = super::ownership::Lifetime::attach(&child)?;
            (
                Process::Local(child),
                pipe_suppressed,
                output,
                log_settings,
                Some(lifetime),
                execution,
            )
        };
        self.running = Some(Running {
            child,
            pipe_suppressed,
            launch,
            output,
            log_settings,
            _lifetime: lifetime,
            _execution: execution,
        });
        log::debug!(
            "内核进程启动完成，代次 {}，服务模式 {}，耗时 {} ms",
            self.snapshot.generation,
            self.running
                .as_ref()
                .is_some_and(|running| matches!(running.child, Process::Service(_))),
            process_started.elapsed().as_millis()
        );
        // Log collection starts with the owned process; runtime data still waits for readiness.
        self.sync_monitor();
        #[cfg(target_os = "macos")]
        {
            let session = self
                .running
                .as_ref()
                .and_then(|running| match &running.child {
                    Process::Service(session) => Some(session.owner_session()),
                    Process::Local(_) => None,
                });
            if let Err(error) = self.system_proxy.service_session(session).await {
                return Err(match self.stop().await {
                    Ok(()) => error,
                    Err(cleanup) => {
                        format!("{error}；代理执行端绑定失败后的内核清理也失败：{cleanup}")
                    }
                });
            }
        }
        self.geo_unknown = false;
        let downloading = crate::bootstrap::geodata_notice(&self.paths).is_some();
        if downloading {
            self.progress("启动内核 · 按需下载 Geo 数据");
        }
        // On a cold boot, adapter initialization can outlast API availability.
        // One startup deadline owns both checks; the hot-reload budget does not shorten it.
        let tun_requested = self
            .running
            .as_ref()
            .ok_or("内核进程不存在")?
            .launch
            .tun_enabled()?;
        let budget = if downloading {
            Duration::from_secs(120)
        } else if tun_requested {
            super::client::CONFIGURATION_READY_TIMEOUT
        } else {
            Duration::from_secs(8)
        };
        let readiness_started = Instant::now();
        let result = self.wait_ready(budget).await;
        log::debug!(
            "内核就绪检查结束，代次 {}，耗时 {} ms，成功 {}",
            self.snapshot.generation,
            readiness_started.elapsed().as_millis(),
            result.is_ok()
        );
        match result {
            Ok(version) => {
                self.snapshot.version = Some(version);
                self.queue_provider_sync();
                log::debug!(
                    "Provider 缓存同步已安排在 15 秒后，代次 {}",
                    self.snapshot.generation
                );
                let selections_started = Instant::now();
                let selections = self.restore_all_selections().await;
                log::debug!(
                    "启动节点选择恢复首轮结束，代次 {}，耗时 {} ms，成功 {}",
                    self.snapshot.generation,
                    selections_started.elapsed().as_millis(),
                    selections.is_ok()
                );
                if let Err(error) = selections {
                    self.runtime_warning = Some(format!("内核已就绪；节点选择恢复失败：{error}"));
                }
                Ok(())
            }
            Err(mut error) => {
                match self.stop().await {
                    Ok(()) => {}
                    Err(cleanup) => {
                        error = format!("{error}；启动失败后的进程清理也失败：{cleanup}")
                    }
                }
                let causes = self
                    .logs
                    .since(log_cursor)
                    .into_iter()
                    .filter(|record| {
                        record.source == crate::logging::Source::Core
                            && record.level == crate::logging::Level::Error
                    })
                    .map(|record| record.message)
                    .collect::<Vec<_>>();
                if !causes.is_empty() {
                    error = format!("{error}；{}", crate::failure::join(&causes));
                }
                Err(error)
            }
        }
    }

    async fn wait_ready(&mut self, budget: Duration) -> Result<String, String> {
        let expected: serde_yaml_ng::Value = serde_yaml_ng::from_str(
            &self
                .running
                .as_ref()
                .ok_or("内核进程不存在")?
                .launch
                .composed,
        )
        .map_err(|error| crate::logging::diagnostic_error("无法读取候选监听设置", error))?;
        // /configs may report the intended port before the local listener accepts connections.
        let local_port = ["mixed-port", "port"]
            .into_iter()
            .filter_map(|key| {
                expected
                    .get(key)?
                    .as_u64()
                    .and_then(|value| u16::try_from(value).ok())
            })
            .find(|port| *port != 0)
            .filter(|_| {
                expected["allow-lan"].as_bool() != Some(true)
                    || matches!(
                        expected["bind-address"].as_str(),
                        None | Some("*" | "0.0.0.0" | "127.0.0.1")
                    )
            });
        let mut last_error = None;
        let ready = tokio::time::timeout(budget, async {
            loop {
                let running = self.running.as_mut().ok_or("内核进程不存在")?;
                if let Process::Service(session) = &mut running.child
                    && let Err(error) = session.status().await
                {
                    if !suki_service::is_read_unavailable(&error) {
                        return Err(error.to_string());
                    }
                    last_error = Some(error.to_string());
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
                if let Some(status) = running.child.try_wait().map_err(|error| {
                    log::error!(
                        "检查内核进程状态失败：{}",
                        crate::logging::error_chain(&error)
                    );
                    format!("无法检查内核进程：{}", error.kind())
                })? {
                    return Err(format!("内核在 API 就绪前退出（{status}）"));
                }
                if let Ok(version) = running.launch.client.version().await {
                    let configured = async {
                        running.launch.client.verify_listeners(&expected).await?;
                        let tun = running.launch.client.verify_tun(&expected).await?;
                        if let Some(port) = local_port {
                            tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
                                .await
                                .map_err(|error| {
                                    format!("本地代理端口 {port} 尚未就绪：{error}")
                                })?;
                        }
                        Ok::<_, String>(tun)
                    }
                    .await;
                    match configured {
                        Ok(tun) => self.snapshot.tun = Some(tun),
                        Err(error) => {
                            last_error = Some(error);
                            tokio::time::sleep(Duration::from_millis(100)).await;
                            continue;
                        }
                    }
                    self.snapshot.service_mode = matches!(running.child, Process::Service(_));
                    if self.snapshot.service_mode {
                        self.snapshot.service_state = super::privileged::probe().await;
                    }
                    // The API and process must belong to this generation and both still exist.
                    if running
                        .child
                        .try_wait()
                        .map_err(|error| {
                            crate::logging::diagnostic_error("无法确认内核存活", error)
                        })?
                        .is_none()
                    {
                        return Ok(version);
                    }
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await;
        ready.unwrap_or_else(|_| {
            Err(match last_error {
                Some(error) => format!("内核未在 {} 秒内就绪：{error}", budget.as_secs()),
                None => format!("Mihomo API 未在 {} 秒内就绪", budget.as_secs()),
            })
        })
    }

    async fn prepare_exit(&mut self) -> Result<(), String> {
        self.stop_validation().await?;
        self.transfer = None;
        self.staging = None;
        self.stop().await?;
        if let Some(recovery) = self.recovery.as_ref() {
            recovery.restore()?;
        }
        self.recovery = None;
        self.upgrade_previous = None;
        self.exit_prepared = true;
        Ok(())
    }

    async fn stop(&mut self) -> Result<(), String> {
        self.stop_validation().await?;
        self.stop_owned().await?;
        self.snapshot.tun = Some(false);
        self.snapshot.service_mode = false;
        self.publish(Phase::Stopped, None);
        Ok(())
    }

    async fn stop_owned(&mut self) -> Result<Option<Launch>, String> {
        self.snapshot.system_proxy = self.system_proxy.clear().await?;
        if self.running.is_some() {
            self.publish(Phase::Stopping, None);
            self.log_target.send_replace(None);
            let running = self.running.as_mut().ok_or("内核进程不存在")?;
            // Child handle is authoritative. Never discover/kill by process name or PID alone.
            running.child.stop().await?;
            #[cfg(target_os = "macos")]
            self.system_proxy.detach_service_session();
            if let Some(mut output) = running.output.take() {
                match tokio::time::timeout(Duration::from_secs(2), &mut output).await {
                    Ok(Ok(Ok(()))) => {}
                    Ok(result) => {
                        log::warn!("内核进程已退出，但日志采集任务未正常结束，结果为{result:?}")
                    }
                    Err(_) => {
                        output.abort();
                        let _ = output.await;
                        log::debug!("内核进程已退出，已强制停止日志采集任务");
                    }
                }
            }
        }
        self.service_disconnect = None;
        self.core_disconnect = None;
        Ok(self.running.take().map(|running| running.launch))
    }

    async fn observe_exit(&mut self) {
        let Some(running) = self.running.as_mut() else {
            return;
        };
        match running.child.try_wait() {
            Ok(Some(status)) => {
                if let Some(output) = running.output.take() {
                    let _ = await_output(output).await;
                }
                self.running = None;
                self.snapshot.tun = Some(false);
                self.snapshot.service_mode = false;
                let cleanup = self.system_proxy.clear().await;
                let error = match cleanup {
                    Ok(observed) => {
                        self.snapshot.system_proxy = observed;
                        format!("内核意外退出（{status}）")
                    }
                    Err(error) => format!("内核意外退出（{status}）；系统代理清理失败：{error}"),
                };
                self.publish(Phase::Failed, Some(error));
            }
            Ok(None) => {}
            Err(error) => {
                let mut error = format!("无法检查内核进程：{}", error.kind());
                if self.snapshot.phase != Phase::Failed
                    && let Err(cleanup) = self.mark_runtime_failed().await
                {
                    error = format!("{error}；{cleanup}");
                }
                self.publish(Phase::Failed, Some(error));
            }
        }
    }
}

pub(super) async fn terminate(child: &mut Child) -> Result<(), String> {
    suki_service::execution::stop_child(child, Duration::from_secs(1))
        .await
        .map_err(|error| format!("停止本应用内核失败：{error}"))
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

async fn await_output(
    mut output: tokio::task::JoinHandle<Result<(), String>>,
) -> Result<(), String> {
    match tokio::time::timeout(Duration::from_secs(2), &mut output).await {
        Ok(Ok(result)) => result,
        Ok(Err(error)) => Err(format!("内核日志任务失败：{error}")),
        Err(_) => {
            output.abort();
            let _ = output.await;
            Err("内核日志读取超时".into())
        }
    }
}
