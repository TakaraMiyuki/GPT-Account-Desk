use super::*;
use std::sync::Mutex;

#[test]
fn snapshot_flags_follow_files_and_refresh_on_every_view() {
    let temp = tempfile::tempdir().unwrap();
    let state = AppState::new(temp.path()).unwrap();
    let saved = Uuid::new_v4();
    let isolated = Uuid::new_v4();
    let missing = Uuid::new_v4();
    assert_eq!(snapshot_flags(&state, 150)(saved), (false, false));
    let auth = Runtime::isolated(&state, isolated).auth();
    fs::create_dir_all(auth.parent().unwrap()).unwrap();
    fs::write(&auth, []).unwrap();
    fs::write(cache(&state, saved), []).unwrap();
    fs::create_dir_all(cache(&state, missing)).unwrap();
    fs::create_dir_all(instance(&state, missing)).unwrap();
    for count in [2, 150] {
        let flags = snapshot_flags(&state, count);
        assert_eq!(flags(saved), (true, false));
        assert_eq!(flags(isolated), (false, true));
        assert_eq!(flags(missing), (false, false));
        assert_eq!(flags(Uuid::new_v4()), (false, false));
    }
    fs::remove_file(&auth).unwrap();
    fs::write(cache(&state, isolated), []).unwrap();
    assert_eq!(snapshot_flags(&state, 150)(isolated), (true, false));
}

#[test]
fn missing_or_ordinary_executable_cannot_stand_in_for_package_alias() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("chatgpt-desktop.exe");
    assert!(!is_app_execution_alias(&path));
    fs::write(&path, []).unwrap();
    assert!(!is_app_execution_alias(&path));
}

#[test]
fn package_launch_keeps_default_and_isolated_profiles_separate() {
    use std::ffi::OsStr;
    let alias = Path::new(r"C:\Fake Apps\chatgpt-desktop.exe");
    let image = Path::new(r"C:\Fake Package\app\ChatGPT.exe");
    let roaming = PathBuf::from(r"D:\模拟 用户\AppData\Roaming");
    let state_root = tempfile::tempdir().unwrap();
    let state = AppState::new(state_root.path()).unwrap();
    let id = Uuid::new_v4();
    for isolated in [false, true] {
        let (runtime, dir) = if isolated {
            let base = state_root
                .path()
                .join("desktop-local")
                .join("instances")
                .join(id.to_string());
            let runtime = Runtime::isolated(&state, id);
            assert_eq!(runtime.home, base.join("home"));
            (runtime, base.join("window"))
        } else {
            let runtime = Runtime {
                home: PathBuf::from(r"D:\custom home"),
                profile: DesktopProfile::native_in(Some(roaming.clone())).unwrap(),
            };
            (runtime, roaming.join(r"Codex\web\Codex"))
        };
        let command = runtime.launch_command(alias, image, None).unwrap();
        let cmd = command.as_std();
        assert_eq!(cmd.get_program(), alias.as_os_str());
        assert_eq!(cmd.get_current_dir(), image.parent());
        let env: std::collections::HashMap<_, _> = cmd.get_envs().collect();
        assert_eq!(
            env[OsStr::new("CODEX_HOME")],
            Some(runtime.home.as_os_str())
        );
        assert_eq!(
            env[OsStr::new("CODEX_ELECTRON_USER_DATA_PATH")],
            Some(dir.as_os_str())
        );
        for key in ["OPENAI_API_KEY", "CODEX_ACCESS_TOKEN", "NODE_OPTIONS"] {
            assert_eq!(env[OsStr::new(key)], None);
        }
        let flag = format!("--user-data-dir={}", dir.display());
        assert_eq!(cmd.get_args().collect::<Vec<_>>(), [OsStr::new(&flag)]);
        if isolated {
            assert_eq!(json!(runtime.profile), json!({"isolated":dir}));
        } else {
            assert_eq!(json!(runtime.profile), json!({"native":dir}));
        }
    }
}

#[test]
fn an_unknown_roaming_directory_must_not_fall_back_to_the_alias_profile() {
    for path in [None, Some(PathBuf::new()), Some(PathBuf::from("relative"))] {
        assert!(DesktopProfile::native_in(path).is_err());
    }
}

fn jwt(v: Value) -> String {
    format!(
        "fixture.{}.mock",
        data_encoding::BASE64URL_NOPAD.encode(v.to_string().as_bytes())
    )
}
fn session(name: &str, space: &str) -> Vec<u8> {
    json!({"auth_mode":"chatgpt","OPENAI_API_KEY":null,"tokens":{
        "id_token":jwt(json!({"email":format!("{name}@example.com")})),
        "access_token":jwt(json!({"https://api.openai.com/auth":{"chatgpt_user_id":format!("user-{name}"),"chatgpt_account_id":space}})),
        "account_id":space, "refresh_token":"fixture-only"
    }}).to_string().into_bytes()
}
struct Mock {
    home: PathBuf,
    events: Mutex<Vec<String>>,
    mode: &'static str,
}
impl Desktop for Mock {
    fn pick_auth(&self) -> Result<Option<PathBuf>, String> {
        Ok((self.mode != "cancel_picker").then(|| self.home.join("import.json")))
    }
    fn progress(&self, _: Uuid, _: &str) {}
    fn default_runtime(&self, _launch: bool) -> Result<Runtime, String> {
        file_store(&self.home)?;
        Ok(Runtime {
            home: self.home.clone(),
            profile: DesktopProfile::native_in(Some(self.home.join("roaming")))?,
        })
    }
    async fn live_temporary(
        &self,
        state: &AppState,
        _exclusive: bool,
    ) -> Result<Vec<Uuid>, String> {
        managed_ids(&root(state).join("temporary"), "")
    }
    async fn verify(
        &self,
        _: AccountClient<'_>,
        data: &[u8],
    ) -> Result<(Identity, crate::model::Observation), String> {
        let mut events = self.events.lock().unwrap();
        events.push("check".into());
        if self.mode == "connection-lost"
            && events.iter().filter(|s| s.as_str() == "check").count() == 1
        {
            return Err(crate::desktop_monitor::CONNECTION_LOST.into());
        }
        if self.mode == "gateway" {
            return Err(crate::desktop_monitor::GATEWAY.into());
        }
        if self.mode == "offline" {
            return Err("offline".into());
        }
        if self.mode == "quota-denied" {
            return Err(crate::desktop_monitor::REAUTH.into());
        }
        let id = identify(data)?;
        let mut obs = codex::initial_observation(&id);
        obs.online_verified_at = Some(obs.checked_at);
        obs.subscription_until = Some(1900000000);
        Ok((id, obs))
    }
    async fn window(
        &self,
        runtime: &Runtime,
        op: &str,
        pid: Option<u32>,
        email: &str,
        proxy: Option<&crate::codex_proxy::ProxyPlan>,
    ) -> Result<String, String> {
        let mut events = self.events.lock().unwrap();
        events.push(op.to_owned());
        if op == "launch" && email == "alice@example.com" && self.mode == "no-rollback-route" {
            panic!("must not reopen the previous account without an eligible route");
        }
        if matches!(runtime.profile, DesktopProfile::Isolated(_)) {
            assert_ne!(runtime.home, self.home);
            if matches!(self.mode, "isolated-open" | "temp-exits") {
                if op == "status" {
                    if self.mode == "temp-exits" && events.iter().any(|e| e == "stop") {
                        return Ok("closed".into());
                    }
                    return Ok("running".into());
                }
                if op == "inspect" {
                    return Ok("open:47".into());
                }
                if op == "stop" {
                    assert_eq!(pid, Some(47));
                    return Ok("closed".into());
                }
            }
            assert_ne!(op, "stop");
            if op == "probe" || op == "inspect" {
                return Ok("closed".into());
            }
        }
        match op {
            "status" if self.mode == "running" => Ok("running".into()),
            "status" => Ok("closed".into()),
            "inspect" if self.mode == "busy" => Ok("active-task".into()),
            "inspect" => Ok("open:31".into()),
            "probe"
                if self.mode == "hidden"
                    || (self.mode == "warming"
                        && events.iter().filter(|op| op.as_str() == "probe").count() <= 2) =>
            {
                Err(WINDOW_HIDDEN.into())
            }
            "probe" if self.mode == "ambiguous" => Err(desktop_switch::AMBIGUOUS_DESKTOP.into()),
            "probe" if self.mode == "busy" => Ok("active-task".into()),
            "probe"
                if matches!(
                    self.mode,
                    "rollback" | "fresh-rollback" | "no-rollback-route"
                ) && events.contains(&"stop".to_string()) =>
            {
                Ok("closed".into())
            }
            "probe" => Ok("open:31".into()),
            "stop" => {
                assert_eq!(pid, Some(31));
                if self.mode == "renew-on-exit" {
                    let mut changed = session("alice", "w1");
                    changed.push(b' ');
                    fs::write(runtime.auth(), changed).unwrap();
                }
                if self.mode == "rotate" {
                    fs::write(runtime.auth(), session("alice", "newer")).unwrap()
                }
                Ok("closed".into())
            }
            "ready" if self.mode == "slow-window" => Ok("opened".into()),
            "ready" if self.mode == "unconfirmed" => Err(WINDOW_LATE.into()),
            "launch" if matches!(self.mode, "slow-window" | "unconfirmed") => {
                Err(WINDOW_LATE.into())
            }
            "launch" => {
                assert_eq!(identify(&read(&runtime.auth())?).unwrap().email, email);
                if self.mode == "rollback"
                    && email == "alice@example.com"
                    && self.home.join("installation_id").is_file()
                {
                    assert_eq!(
                        proxy.unwrap().chromium_args()[0],
                        "--proxy-server=http://alice.test:8111"
                    );
                }
                if matches!(
                    self.mode,
                    "rollback" | "fresh-rollback" | "no-rollback-route"
                ) && email == "bob@example.com"
                {
                    return Err("launch failed".into());
                }
                Ok("opened".into())
            }
            _ => panic!("unexpected call"),
        }
    }
}

struct Fixture {
    _temp: tempfile::TempDir,
    state: AppState,
    mock: Mock,
    ids: [Uuid; 2],
}
impl Fixture {
    fn new(mode: &'static str) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let state = AppState::new(temp.path()).unwrap();
        let mut vault = crate::Vault::new("only-for-fake-tests").unwrap();
        let (accounts, _) = crate::import::plan(
            "alice@example.com----sample----\nbob@example.com----sample----",
            &[],
            &Default::default(),
        )
        .unwrap();
        let ids = [accounts[0].info.id, accounts[1].info.id];
        vault.book.accounts = accounts;
        state.guard().unwrap().current = Some(vault);
        let home = temp.path().join("fake-desktop");
        fs::create_dir_all(&home).unwrap();
        fs::write(home.join("auth.json"), session("alice", "w1")).unwrap();
        save(&cache(&state, ids[1]), ids[1], &session("bob", "w2")).unwrap();
        Self {
            _temp: temp,
            state,
            ids,
            mock: Mock {
                home,
                mode,
                events: Mutex::new(vec![]),
            },
        }
    }
    fn request(&self, n: usize) -> Request {
        let mut inner = self.state.guard().unwrap();
        let vault = inner.vault().unwrap();
        let row = &vault.book.accounts[n];
        Request {
            id: self.ids[n],
            edit_version: vault.edit_version(row).unwrap(),
            vault_generation: 0,
            attempt: Uuid::new_v4(),
            action: Action::Switch,
            fresh: None,

            wait_for_idle: false,
            automatic: false,
        }
    }
    fn job<'a>(&'a self, r: &'a Request) -> Job<'a, Mock> {
        Job {
            sample: Default::default(),
            state: &self.state,
            window: &self.mock,
            req: r,
            target: r.check(&self.state, None).unwrap(),
            attempt: Arc::new(login::Attempt::new()),
        }
    }
    fn current(&self) -> Vec<u8> {
        fs::read(self.mock.home.join("auth.json")).unwrap()
    }
}

fn set_test_egress(f: &Fixture, n: usize, host: Option<&str>) {
    let mut inner = f.state.guard().unwrap();
    let book = &mut inner.vault().unwrap().book;
    let id = f.ids[n];
    match host {
        Some(host) => {
            book.account_egress.insert(
                id,
                crate::codex_proxy::AccountEgress {
                    url: format!("http://{host}.test:8111"),
                    ..Default::default()
                },
            );
        }
        None => {
            book.account_egress.remove(&id);
        }
    }
}

fn enable_test_identity(f: &Fixture, n: usize) {
    let mut inner = f.state.guard().unwrap();
    let book = &mut inner.vault().unwrap().book;
    book.settings.codex_proxy = crate::codex_proxy::Mode::Off;
    book.account_identity.insert(
        f.ids[n],
        crate::identity::AccountIdentity {
            enabled: true,
            installation_id: Some(Uuid::new_v4().to_string()),
            updated_at: None,
        },
    );
}

fn rebind_alice(f: &Fixture) {
    let mut inner = f.state.guard().unwrap();
    let row = &mut inner.vault().unwrap().book.accounts[0];
    row.info.previous_email = std::mem::replace(&mut row.info.email, "new@example.com".into());
    row.owner = Some(ownership::Owner {
        user_id: "user-alice".into(),
        workspace_id: Some("w1".into()),
        confirmed_at: 100,
    });
}

#[tokio::test]
async fn outgoing_rebind_matches_pinned_identity_and_preserves_newer_cache() {
    for saved in [false, true] {
        let f = Fixture::new("ok");
        rebind_alice(&f);
        let path = cache(&f.state, f.ids[0]);
        let mut updated: Value = serde_json::from_slice(&f.current()).unwrap();
        updated["tokens"]["id_token"] = json!(jwt(json!({"email":"new@example.com"})));
        let fresh = updated.to_string().into_bytes();
        if saved {
            save(&path, f.ids[0], &fresh).unwrap()
        }
        let preview = outgoing_view(
            f.state.guard().unwrap().vault().unwrap(),
            &f.state.path,
            &identify(&f.current()).unwrap(),
        );
        assert_eq!(preview["staleEmail"], true);
        assert_eq!(preview["email"], "al***@example.com");
        f.job(&f.request(1)).run().await.unwrap();
        assert_eq!(f.current(), session("bob", "w2"));
        assert_eq!(
            *load(&path, f.ids[0]).unwrap(),
            if saved { fresh } else { session("alice", "w1") }
        );
        if saved {
            f.job(&f.request(0)).run().await.unwrap();
            assert_eq!(identify(&f.current()).unwrap().email, "new@example.com");
        }
    }
}

#[tokio::test]
async fn outgoing_does_not_guess_by_previous_address_or_partial_identity() {
    for mode in [
        "unknown",
        "previous",
        "duplicate",
        "workspace",
        "partial",
        "frozen",
        "archived",
        "different",
    ] {
        let f = Fixture::new("ok");
        rebind_alice(&f);
        {
            let mut inner = f.state.guard().unwrap();
            let rows = &mut inner.vault().unwrap().book.accounts;
            match mode {
                "unknown" => {
                    rows[0].owner = None;
                    rows[0].info.previous_email.clear();
                }
                "previous" => rows[0].owner = None,
                "duplicate" => rows[1].owner = rows[0].owner.clone(),
                "workspace" => rows[0].owner.as_mut().unwrap().workspace_id = Some("other".into()),
                "partial" => rows[0].owner.as_mut().unwrap().workspace_id = None,
                "frozen" => rows[0].info.availability = crate::Availability::Frozen,
                "archived" => rows[0].archived_at = Some(100),
                _ => rows[0].owner.as_mut().unwrap().user_id = "different".into(),
            }
        }
        let error = f.job(&f.request(1)).run().await.unwrap_err();
        assert!(
            !error.contains("未收录") && !error.contains("@example.com"),
            "{mode}"
        );
        assert!(f.mock.events.lock().unwrap().is_empty(), "{mode}");
        assert_eq!(f.current(), session("alice", "w1"));
        assert!(!cache(&f.state, f.ids[0]).exists());
    }
}

#[tokio::test]
async fn k2_withdrawn_desktop_can_only_switch_out_without_caching() {
    for mode in [
        "ok",
        "rotate",
        "rollback",
        "wrong-user",
        "wrong-workspace",
        "incomplete",
        "unknown",
    ] {
        let f = Fixture::new(mode);
        let stale = f.request(0);
        let target = f.request(1);
        let mut identity = identify(&f.current()).unwrap();
        match mode {
            "wrong-user" => identity.user_id = Some("different".into()),
            "wrong-workspace" => identity.workspace_id = Some("different".into()),
            "incomplete" => identity.workspace_id = None,
            "unknown" => identity.email = "unknown@example.com".into(),
            _ => (),
        }
        {
            let mut inner = f.state.guard().unwrap();
            let v = inner.vault().unwrap();
            device_book::tests::withdraw_active_fixture(v, &f.state.path, f.ids[0], &identity);
            let preview = outgoing_view(v, &f.state.path, &identify(&f.current()).unwrap());
            if matches!(mode, "ok" | "rotate" | "rollback") {
                assert_eq!(preview["withdrawn"], true);
                assert!(preview.get("issue").is_none());
            } else {
                assert!(preview["issue"].is_string());
            }
        }
        assert!(stale.check(&f.state, None).is_err());
        let result = f.job(&target).run().await;
        if mode == "ok" {
            result.unwrap();
            assert_eq!(f.current(), session("bob", "w2"));
        } else {
            assert!(result.is_err(), "{mode}");
            assert_eq!(
                f.current(),
                session("alice", if mode == "rotate" { "newer" } else { "w1" })
            );
            if !matches!(mode, "rotate" | "rollback") {
                assert!(f.mock.events.lock().unwrap().is_empty());
            }
        }
        assert!(!cache(&f.state, f.ids[0]).exists());
    }
}

#[tokio::test]
async fn switch_protects_the_outgoing_cache_before_stopping_the_desktop() {
    let f = Fixture::new("ok");
    let deleting = f
        .state
        .codex_jobs
        .start(crate::CodexJob::Remove(f.ids[0]))
        .unwrap();
    let before = f.current();
    let error = f.job(&f.request(1)).run().await.unwrap_err();
    assert!(error.contains("正在删除"));
    assert_eq!(f.current(), before);
    assert!(f.mock.events.lock().unwrap().is_empty());
    drop(deleting);
    f.job(&f.request(1)).run().await.unwrap();
    assert_eq!(f.current(), session("bob", "w2"));
}

#[tokio::test]
async fn switches_back_using_protected_cache() {
    let f = Fixture::new("ok");
    f.job(&f.request(1)).run().await.unwrap();
    assert_eq!(f.current(), session("bob", "w2"));
    assert_eq!(
        *f.mock.events.lock().unwrap(),
        ["check", "probe", "stop", "launch"]
    );
    let path = cache(&f.state, f.ids[0]);
    assert!(!cache(&f.state, f.ids[1]).exists());
    assert!(!String::from_utf8_lossy(&read(&path).unwrap()).contains("fixture-only"));
    assert!(load(&path, f.ids[1]).is_err());
    f.job(&f.request(0)).run().await.unwrap();
    assert_eq!(f.current(), session("alice", "w1"));
    assert!(!path.exists());
}
#[tokio::test]
async fn default_is_untouched_on_busy_failed_preflight_or_stale_confirmation() {
    for mode in [
        "busy",
        "offline",
        "cancel",
        "locked",
        "stale",
        "keyring",
        "mismatch",
        "ambiguous",
    ] {
        let f = Fixture::new(mode);
        let r = f.request(1);
        let job = f.job(&r);
        match mode {
            "cancel" => {
                job.attempt.cancel();
            }
            "locked" => f.state.guard().unwrap().lock(),
            "stale" => {
                f.state.guard().unwrap().vault().unwrap().book.accounts[1]
                    .info
                    .email = "other@example.com".into()
            }
            "keyring" => fs::write(
                f.mock.home.join("config.toml"),
                "cli_auth_credentials_store='keyring'",
            )
            .unwrap(),
            "mismatch" => save(&cache(&f.state, r.id), r.id, &session("alice", "w1")).unwrap(),
            _ => {}
        }
        assert!(job.run().await.is_err(), "{mode}");
        assert!(!f
            .mock
            .events
            .lock()
            .unwrap()
            .iter()
            .any(|evt| evt == "stop" || evt == "launch"));
        assert_eq!(f.current(), session("alice", "w1"))
    }
}
#[tokio::test]
async fn transient_verification_retries_only_the_read_before_exit() {
    let f = Fixture::new("connection-lost");
    f.job(&f.request(1)).run().await.unwrap();
    let events = f.mock.events.lock().unwrap();
    assert_eq!(&events[..2], &["check", "check"]);
    assert_eq!(events.iter().filter(|op| op.as_str() == "stop").count(), 1);
    assert_eq!(f.current(), session("bob", "w2"));
}

#[tokio::test]
async fn late_window_rechecks_once_without_relaunching_or_replacing_auth() {
    for (mode, expected) in [
        ("slow-window", "success"),
        ("unconfirmed", "submitted"),
        ("rollback", "restored"),
        ("busy", "failed"),
    ] {
        let f = Fixture::new(mode);
        let mut phase = SwitchPhase::default();
        let result = f.job(&f.request(1)).run_tracked(&mut phase).await;
        assert_eq!(phase.outcome(&result), expected);
        if matches!(mode, "slow-window" | "unconfirmed") {
            let events = f.mock.events.lock().unwrap();
            for op in ["stop", "launch", "ready"] {
                assert_eq!(events.iter().filter(|e| e.as_str() == op).count(), 1);
            }
            assert_eq!(f.current(), session("bob", "w2"));
        }
    }
    assert_eq!(
        SwitchPhase::Verified.outcome(&Err("cleanup error".into())),
        "cleanup"
    );
}

#[tokio::test]
async fn preserves_external_rotation_and_restores_after_failed_launch() {
    for mode in ["rotate", "rollback"] {
        let f = Fixture::new(mode);
        assert!(f.job(&f.request(1)).run().await.is_err());
        assert_eq!(
            f.current(),
            session("alice", if mode == "rotate" { "newer" } else { "w1" })
        );
        assert_eq!(
            *load(&cache(&f.state, f.ids[1]), f.ids[1]).unwrap(),
            session("bob", "w2")
        );
    }
}
#[tokio::test]
async fn fresh_instance_is_signed_in_without_inheriting_sessions_or_touching_default() {
    let f = Fixture::new("ok");
    let mut req = f.request(1);
    req.action = Action::FreshInstance;
    let normal = Runtime::isolated(&f.state, req.id);
    vault::write_atomic(&normal.auth(), &session("bob", "w2")).unwrap();
    let runtime = temporary(&f.state, req.id);
    f.job(&req).run().await.unwrap();
    assert_eq!(fs::read(runtime.auth()).unwrap(), session("bob", "w2"));
    let old = crate::identity::read_installation_id(&runtime.home)
        .unwrap()
        .unwrap();
    fs::write(runtime.home.join("history"), b"old").unwrap();
    fs::write(runtime.profile.directory().join("cookies"), b"old").unwrap();
    req = f.request(1);
    req.action = Action::FreshInstance;
    f.job(&req).run().await.unwrap();
    assert_ne!(
        old,
        crate::identity::read_installation_id(&runtime.home)
            .unwrap()
            .unwrap()
    );
    assert!(!runtime.home.join("history").exists());
    let settings = runtime.home.join(".codex-global-state.json");
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fs::read(settings).unwrap()).unwrap(),
        json!({"notifications-turn-mode": "off"})
    );
    assert!(!normal.home.join(".codex-global-state.json").exists());
    assert!(!runtime.profile.directory().join("cookies").exists());
    assert_eq!(fs::read(runtime.auth()).unwrap(), session("bob", "w2"));
    assert_eq!(f.current(), session("alice", "w1"));
    assert!(clean_closed(&f.state, &f.mock, 0)
        .await
        .unwrap()
        .contains("已清理 1"));
    assert!(!runtime.home.exists());
    assert!(normal.auth().exists());
    assert!(has_saved(&f.state, req.id));
    assert_eq!(f.current(), session("alice", "w1"));
    let events = f.mock.events.lock().unwrap();
    assert!(
        events.iter().position(|x| x == "stop").unwrap()
            < events.iter().position(|x| x == "launch").unwrap()
    );
}

#[tokio::test]
async fn current_login_supports_fresh_restart_without_cache_or_reimport() {
    for mode in ["ok", "renew-on-exit", "busy"] {
        let f = Fixture::new(mode);
        let mut req = f.request(0);
        req.fresh = Some(FreshOptions {
            installation: true,
            ..Default::default()
        });
        let old = crate::identity::ensure_installation_id(&f.mock.home).unwrap();
        let result = f.job(&req).run().await;
        assert_eq!(result.is_ok(), mode != "busy", "{result:?}");
        assert_eq!(
            crate::identity::read_installation_id(&f.mock.home)
                .unwrap()
                .unwrap()
                == old,
            mode == "busy"
        );
        let mut expected = session("alice", "w1");
        if mode == "renew-on-exit" {
            expected.push(b' ');
        }
        assert_eq!(f.current(), expected);
        assert!(!has_saved(&f.state, req.id));
    }
}

#[tokio::test]
async fn temporary_login_accepts_current_and_blocks_if_another_temporary_owner_survives() {
    for mode in ["ok", "isolated-open"] {
        let f = Fixture::new(mode);
        let mut req = f.request(0);
        req.action = Action::FreshInstance;
        fs::create_dir_all(temporary_base(&f.state, f.ids[1])).unwrap();
        let result = f.job(&req).run().await;
        assert_eq!(result.is_ok(), mode == "ok", "{result:?}");
        assert_eq!(f.current(), session("alice", "w1"));
        assert_eq!(temporary(&f.state, req.id).auth().exists(), mode == "ok");
        if mode == "isolated-open" {
            assert!(!f.mock.events.lock().unwrap().contains(&"launch".to_owned()));
        }
    }
}

#[tokio::test]
async fn switching_back_waits_for_other_temporary_owner_before_launching() {
    for mode in ["temp-exits", "isolated-open"] {
        for index in [0, 1] {
            let f = Fixture::new(mode);
            fs::create_dir_all(temporary_base(&f.state, Uuid::new_v4())).unwrap();
            let result = f.job(&f.request(index)).run().await;
            let events = f.mock.events.lock().unwrap();
            assert_eq!(result.is_ok(), mode == "temp-exits", "{result:?}");
            assert_eq!(events.iter().any(|e| e == "launch"), mode == "temp-exits");
            assert!(events
                .windows(3)
                .any(|es| es == ["inspect", "stop", "status"]));
            if mode == "isolated-open" {
                assert_eq!(f.current(), session("alice", "w1"));
            }
        }
    }
}

#[tokio::test]
async fn temporary_cleanup_preserves_running_and_unmarked_profiles() {
    for mode in ["isolated-open", "ok"] {
        let f = Fixture::new(mode);
        let id = f.ids[1];
        let base = temporary_base(&f.state, id);
        fs::create_dir_all(base.join("home")).unwrap();
        if mode == "isolated-open" {
            fs::write(base.join(TEMP_MARKER), id.to_string()).unwrap();
        }
        assert!(clean_closed(&f.state, &f.mock, 99).await.is_err());
        assert!(clean_closed(&f.state, &f.mock, 0)
            .await
            .unwrap()
            .contains("已清理 0"));
        assert!(base.join("home").exists());
    }
}

#[tokio::test]
async fn fresh_instance_refuses_busy_missing_and_mismatched_login() {
    for mode in ["isolated-open", "missing", "wrong", "busy", "running"] {
        let f = Fixture::new(mode);
        let mut r = f.request(1);
        r.action = Action::FreshInstance;
        if mode == "missing" {
            remove(&cache(&f.state, r.id)).unwrap();
        }
        if mode == "wrong" {
            save(&cache(&f.state, r.id), r.id, &session("alice", "w1")).unwrap();
        }
        assert!(f.job(&r).run().await.is_err());
        assert!(!temporary_base(&f.state, r.id).exists());
        assert!(!f.mock.events.lock().unwrap().contains(&"launch".to_owned()));
    }
}

#[tokio::test]
async fn isolated_launch_and_unlink_leave_both_other_stores_untouched() {
    let f = Fixture::new("ok");
    let mut r = f.request(1);
    r.action = Action::Instance;
    let runtime = Runtime::isolated(&f.state, r.id);
    vault::write_atomic(&runtime.auth(), &session("bob", "w2")).unwrap();
    f.job(&r).run().await.unwrap();
    r.action = Action::ForgetInstance;
    f.job(&r).run().await.unwrap();
    assert!(!runtime.auth().exists());
    assert_eq!(f.current(), session("alice", "w1"));
    assert!(cache(&f.state, r.id).is_file());
}
#[test]
fn rejects_unsafe_or_ambiguous_files_and_stale_edits() {
    let f = Fixture::new("ok");
    let mut r = f.request(1);
    r.vault_generation = 1;
    assert!(r.check(&f.state, None).is_err());
    r.vault_generation = 0;
    r.edit_version.clear();
    assert!(r.check(&f.state, None).is_err());
    let mut doc: Value = serde_json::from_slice(&session("bob", "w2")).unwrap();
    doc["OPENAI_API_KEY"] = json!("mock");
    assert!(identify(doc.to_string().as_bytes()).is_err());
    doc["OPENAI_API_KEY"] = Value::Null;
    doc["tokens"]["account_id"] = json!("other");
    assert!(identify(doc.to_string().as_bytes()).is_err());
    for config in [
        "cli_auth_credentials_store='auto'",
        "cli_auth_credentials_store='ephemeral'",
        "broken = [",
    ] {
        fs::write(f.mock.home.join("config.toml"), config).unwrap();
        assert!(file_store(&f.mock.home).is_err())
    }
}

#[tokio::test]
async fn verified_workspace_is_pinned_and_replacement_is_rejected() {
    let f = Fixture::new("ok");
    f.job(&f.request(1)).run().await.unwrap();
    let other = identify(&session("bob", "another")).unwrap();
    assert!(f.request(1).check(&f.state, Some(&other)).is_err());
    let saved = crate::Vault::from_file(&f.state.path, "only-for-fake-tests").unwrap();
    assert_eq!(
        saved.book.accounts[1]
            .owner
            .as_ref()
            .unwrap()
            .workspace_id
            .as_deref(),
        Some("w2")
    );
}

#[tokio::test]
async fn other_data_directory_cannot_replace_a_locked_desktop() {
    let f = Fixture::new("ok");
    let held = exclusive(&f.mock.home.join(".account-desk-switch.lock")).unwrap();
    assert!(f
        .job(&f.request(1))
        .run()
        .await
        .unwrap_err()
        .contains("其他换号操作"));
    assert!(f.mock.events.lock().unwrap().is_empty());
    drop(held);
    f.job(&f.request(1)).run().await.unwrap();
}

#[tokio::test]
async fn switch_reuses_closed_instance_and_records_verified_status_without_cli_link() {
    let f = Fixture::new("ok");
    let req = f.request(1);
    remove(&cache(&f.state, req.id)).unwrap();
    let runtime = Runtime::isolated(&f.state, req.id);
    vault::write_atomic(&runtime.auth(), &session("bob", "w2")).unwrap();
    let job = f.job(&req);
    job.run().await.unwrap();
    assert!(!runtime.auth().exists());
    assert_eq!(f.current(), session("bob", "w2"));
    let obs = job.sample.lock().unwrap().take().unwrap();
    store_sample(&f.state, &req, &job.target.proxy, obs).unwrap();
    let saved = crate::Vault::from_file(&f.state.path, "only-for-fake-tests").unwrap();
    let row = &saved.book.accounts[1];
    assert!(row.link.is_none());
    assert_eq!(
        row.observation().unwrap().subscription_until,
        Some(1900000000)
    );
}

#[tokio::test]
async fn missing_auth_does_not_launch_login_or_stop_desktop() {
    let f = Fixture::new("ok");
    let req = f.request(1);
    remove(&cache(&f.state, req.id)).unwrap();
    assert!(f.job(&req).run().await.unwrap_err().contains("先授权"));
    assert!(f.mock.events.lock().unwrap().is_empty());
    assert_eq!(f.current(), session("alice", "w1"));
}

#[tokio::test]
async fn normal_exit_preserves_updated_session_for_same_identity() {
    let f = Fixture::new("renew-on-exit");
    f.job(&f.request(1)).run().await.unwrap();
    let mut latest = session("alice", "w1");
    latest.push(b' ');
    assert_eq!(
        load(&cache(&f.state, f.ids[0]), f.ids[0])
            .unwrap()
            .as_slice(),
        latest
    );
}

#[tokio::test]
async fn a_wait_survives_identity_edits_and_prevents_switch_before_window_work() {
    let f = Fixture::new("ok");
    let req = f.request(1);
    f.state.upstream_limits.defer(req.id, 300);
    enable_test_identity(&f, 1);
    set_test_egress(&f, 1, Some("bob"));
    let before = f.current();
    assert_eq!(f.job(&req).run().await.unwrap_err(), crate::upstream::WAIT);
    assert_eq!(before, f.current());
    assert!(f.mock.events.lock().unwrap().is_empty());
    let mut clear = f.request(1);
    clear.action = Action::Forget;
    assert!(f.job(&clear).run().await.is_ok());
    assert_eq!(
        f.state.upstream_limits.check(req.id),
        Err(crate::upstream::WAIT)
    );
    assert!(f.state.upstream_limits.check(f.ids[0]).is_ok());
}

#[tokio::test]
async fn refusal_pauses_background_reads_until_a_successful_manual_verification() {
    let f = Fixture::new("ok");
    let req = f.request(1);
    let raw = desktop_snapshot(&f.state, req.id, 0).unwrap();
    let proxy = req.check(&f.state, None).unwrap().proxy;
    let status = || {
        let mut flags = json!({});
        f.state
            .guard()
            .unwrap()
            .monitor
            .annotate(&Value::Null, req.id, &mut flags);
        flags
    };
    let refused = Err(crate::desktop_monitor::FORBIDDEN.to_owned());
    assert!(finish_saved_sample(&f.state, &req, &proxy, &raw, refused).is_err());
    assert_eq!(status()["monitorRefused"], true);
    assert_eq!(status()["monitorPaused"], false);
    let success = f
        .mock
        .verify(f.state.upstream_limits.account(req.id, &proxy), &raw)
        .await;
    assert!(finish_saved_sample(&f.state, &req, &proxy, &raw, success).unwrap());
    assert!(status()["monitorRefused"].is_null());
}

#[test]
fn fixed_egress_policy_preserves_legacy_access_and_local_cleanup() {
    let f = Fixture::new("ok");
    let mut r = f.request(1);
    assert!(!r.check(&f.state, None).unwrap().proxy.is_explicit());
    enable_test_identity(&f, 1);
    for action in [
        Action::Authorize,
        Action::Switch,
        Action::Instance,
        Action::FreshInstance,
    ] {
        r.action = action;
        assert!(r.check(&f.state, None).err().unwrap().contains("固定出口"));
    }
    for action in [Action::Forget, Action::ForgetInstance, Action::Revoke] {
        r.action = action;
        assert!(r.check(&f.state, None).is_ok());
    }
    set_test_egress(&f, 1, Some("bob"));
    assert!(f
        .request(1)
        .check(&f.state, None)
        .unwrap()
        .proxy
        .is_explicit());
}

#[tokio::test]
async fn rollback_restores_credentials_but_never_launches_with_shared_egress() {
    let f = Fixture::new("no-rollback-route");
    enable_test_identity(&f, 0);
    set_test_egress(&f, 1, Some("bob"));
    let reason = f.job(&f.request(1)).run().await.unwrap_err();
    assert!(
        reason.contains("已恢复原授权") && reason.contains("固定出口"),
        "{reason}"
    );
    assert_eq!(f.current(), session("alice", "w1"));
    assert_eq!(
        f.mock
            .events
            .lock()
            .unwrap()
            .iter()
            .filter(|e| *e == "launch")
            .count(),
        1
    );
    let f = Fixture::new("ok");
    enable_test_identity(&f, 0);
    f.job(&f.request(1)).run().await.unwrap();
    assert_eq!(f.current(), session("bob", "w2"));
}

#[test]
fn fingerprint_requires_credentials_before_egress_and_detects_route_changes() {
    let f = Fixture::new("ok");
    enable_test_identity(&f, 0);
    let probe = |n: usize| {
        let version = {
            let mut inner = f.state.guard().unwrap();
            let v = inner.vault().unwrap();
            v.probe_version(&v.book.accounts[n]).unwrap()
        };
        fingerprint_auth(&f.state, f.ids[n], 0, &version)
    };
    assert!(probe(0).err().unwrap().contains("请先授权"));
    assert!(probe(1).err().unwrap().contains("固定出口"));
    set_test_egress(&f, 1, Some("old"));
    let initial = probe(1).unwrap();
    set_test_egress(&f, 1, None);
    assert!(probe(1).is_err());
    set_test_egress(&f, 1, Some("old"));
    enable_test_identity(&f, 1);
    let enabled = probe(1).unwrap();
    assert!(initial != enabled);
    set_test_egress(&f, 1, Some("new"));
    let changed = probe(1).unwrap();
    assert!(enabled.0 == changed.0 && enabled.1 != changed.1);
}

#[tokio::test]
async fn quota_from_previous_route_never_writes_or_pauses_monitoring() {
    let f = Fixture::new("ok");
    enable_test_identity(&f, 1);
    set_test_egress(&f, 1, Some("old"));
    let req = f.request(1);
    let raw = desktop_snapshot(&f.state, req.id, 0).unwrap();
    let proxy = req
        .check(&f.state, Some(&identify(&raw).unwrap()))
        .unwrap()
        .proxy;
    let success = f
        .mock
        .verify(f.state.upstream_limits.account(req.id, &proxy), &raw)
        .await;
    set_test_egress(&f, 1, Some("new"));
    let denied = Err(crate::desktop_monitor::REAUTH.to_owned());
    assert!(!finish_saved_sample(&f.state, &req, &proxy, &raw, denied).unwrap());
    assert!(!finish_saved_sample(&f.state, &req, &proxy, &raw, success).unwrap());
    assert!(store_sample(&f.state, &req, &proxy, verified_for(&raw, "plus")).is_err());
    let mut inner = f.state.guard().unwrap();
    let mut flags = json!({});
    inner.monitor.annotate(&Value::Null, req.id, &mut flags);
    assert_eq!(flags["monitorPaused"], false);
    assert!(inner.vault().unwrap().book.accounts[1].desktop.is_none());
}

#[test]
fn fingerprint_accepts_saved_auth_offline_and_rejects_changed_identity() {
    let f = Fixture::new("offline");
    set_test_egress(&f, 1, Some("bob"));
    let id = f.ids[1];
    let version = {
        let mut inner = f.state.guard().unwrap();
        let vault = inner.vault().unwrap();
        let row = crate::get_account_mut(&mut vault.book.accounts, id).unwrap();
        let old = row.clone();
        row.info.plan = crate::model::Plan::Pro200;
        row.info.updated_at += 1;
        vault.probe_version(&old).unwrap()
    };
    let (raw, _) = fingerprint_auth(&f.state, id, 0, &version).unwrap();
    assert_eq!(identify(&raw).unwrap().email, "bob@example.com");
    assert!(fingerprint_auth(&f.state, f.ids[0], 0, &version).is_err());
    assert!(fingerprint_auth(&f.state, id, 1, &version).is_err());
    let mut inner = f.state.guard().unwrap();
    let vault = inner.vault().unwrap();
    crate::get_account_mut(&mut vault.book.accounts, id)
        .unwrap()
        .info
        .email = "other@example.com".into();
    drop(inner);
    assert!(fingerprint_auth(&f.state, id, 0, &version).is_err());
}

fn verified_for(raw: &[u8], plan: &str) -> crate::model::Observation {
    let mut obs = codex::initial_observation(&identify(raw).unwrap());
    obs.online_verified_at = Some(obs.checked_at);
    obs.plan = Some(plan.into());
    obs
}

#[tokio::test]
async fn unchanged_renewal_requires_a_second_online_check_before_switching() {
    for mode in ["ok", "quota-denied", "offline"] {
        let f = Fixture::new(mode);
        let req = f.request(1);
        let path = cache(&f.state, req.id);
        let prior = load(&path, req.id).unwrap();
        let job = f.job(&req);
        let result = job
            .verify_renewal(&prior, Ok(prior.clone()), Some(&path))
            .await;
        match mode {
            "ok" => assert_eq!(result.unwrap().1.email, "bob@example.com"),
            "quota-denied" => assert!(result.err().unwrap().contains("401")),
            _ => assert_eq!(result.err().unwrap(), "offline"),
        }
        assert_eq!(*f.mock.events.lock().unwrap(), ["check"]);
        assert_eq!(f.current(), session("alice", "w1"));
        assert!(load(&path, req.id).unwrap() == prior);
    }
}

#[tokio::test]
async fn failed_renewal_or_wrong_workspace_never_replaces_saved_session() {
    let f = Fixture::new("ok");
    let req = f.request(1);
    let path = cache(&f.state, req.id);
    let prior = load(&path, req.id).unwrap();
    let job = f.job(&req);
    for staged in [
        Err(codex::Failure::Auth.message().into()),
        Err(codex::Failure::SignedOut.message().into()),
        Ok(Zeroizing::new(session("bob", "other"))),
    ] {
        assert!(job
            .verify_renewal(&prior, staged, Some(&path))
            .await
            .is_err());
        assert!(load(&path, req.id).unwrap() == prior);
    }
    assert!(f.mock.events.lock().unwrap().is_empty());
}

#[test]
fn stale_401_after_explicit_login_cannot_pause_the_new_session() {
    let f = Fixture::new("ok");
    let original = f.request(1);
    let path = cache(&f.state, original.id);
    let prior = load(&path, original.id).unwrap();
    let mut login = f.request(1);
    login.action = Action::Authorize;
    let mut doc: Value = serde_json::from_slice(&prior).unwrap();
    doc["tokens"]["id_token"] = json!(doc["tokens"]["id_token"]
        .as_str()
        .unwrap()
        .replace(".mock", ".new"));
    let new = serde_json::to_vec(&doc).unwrap();
    f.job(&login)
        .finish_authorization(&path, &new, verified_for(&new, "plus"))
        .unwrap();

    let paused = || {
        let mut flags = json!({});
        f.state
            .guard()
            .unwrap()
            .monitor
            .annotate(&Value::Null, original.id, &mut flags);
        flags["monitorPaused"] == true
    };
    let denied = || Err(crate::desktop_monitor::REAUTH.to_owned());
    let proxy = f.request(1).check(&f.state, None).unwrap().proxy;
    assert!(!finish_saved_sample(&f.state, &original, &proxy, &prior, denied()).unwrap());
    assert!(!paused());
    let current = f.request(1);
    assert!(
        finish_saved_sample(&f.state, &current, &proxy, &new, denied())
            .unwrap_err()
            .contains("401")
    );
    assert!(paused());
    let success = Ok((identify(&new).unwrap(), verified_for(&new, "plus")));
    assert!(finish_saved_sample(&f.state, &current, &proxy, &new, success).unwrap());
    assert!(!paused());
}

#[test]
fn explicit_team_login_updates_personal_free_and_drops_old_expiry() {
    let f = Fixture::new("ok");
    let old = session("bob", "w2");
    let mut team = verified_for(&old, "business");
    team.subscription_until = Some(1900000000);
    team.subscription_check = Some(crate::model::SubscriptionCheck {
        source: "subscription".into(),
        until: Some(1900000000),
        checked_at: team.checked_at,
    });
    store_sample(
        &f.state,
        &f.request(1),
        &f.request(1).check(&f.state, None).unwrap().proxy,
        team,
    )
    .unwrap();
    let mut req = f.request(1);
    req.action = Action::Authorize;
    let personal = session("bob", "personal");
    let job = f.job(&req);
    let path = cache(&f.state, req.id);
    assert!(job.target.prefer_team);
    assert!(req
        .check(&f.state, Some(&identify(&personal).unwrap()))
        .is_err());
    let mut unverified = verified_for(&personal, "free");
    unverified.online_verified_at = None;
    assert!(job
        .finish_authorization(&path, &personal, unverified)
        .is_err());
    for (raw, plan) in [
        (session("alice", "personal"), "free"),
        (session("bob", "other"), "team"),
    ] {
        assert!(job
            .finish_authorization(&path, &raw, verified_for(&raw, plan))
            .is_err());
    }
    assert_eq!(&*load(&path, req.id).unwrap(), &old);
    job.finish_authorization(&path, &personal, verified_for(&personal, "free"))
        .unwrap();
    let saved = crate::Vault::from_file(&f.state.path, "only-for-fake-tests").unwrap();
    let row = &saved.book.accounts[1];
    assert_eq!(row.info.plan, crate::model::Plan::Free);
    assert_eq!(
        row.owner.as_ref().unwrap().workspace_id.as_deref(),
        Some("personal")
    );
    assert_eq!(row.desktop.as_ref().unwrap().subscription_until, None);
    assert_eq!(
        row.desktop
            .as_ref()
            .unwrap()
            .subscription_check
            .as_ref()
            .unwrap()
            .source,
        "free"
    );
    assert_eq!(&*load(&path, req.id).unwrap(), &personal);
    assert_eq!(f.current(), session("alice", "w1"));
    assert!(f
        .request(1)
        .check(&f.state, Some(&identify(&old).unwrap()))
        .is_err());
}

#[test]
fn free_online_observation_clears_paid_dates_even_with_same_workspace() {
    let f = Fixture::new("ok");
    let raw = session("bob", "w2");
    let mut team = verified_for(&raw, "team");
    team.subscription_until = Some(1900000000);
    store_sample(
        &f.state,
        &f.request(1),
        &f.request(1).check(&f.state, None).unwrap().proxy,
        team,
    )
    .unwrap();
    let mut free = verified_for(&raw, "free");
    free.subscription_until = Some(1900000000);
    store_sample(
        &f.state,
        &f.request(1),
        &f.request(1).check(&f.state, None).unwrap().proxy,
        free,
    )
    .unwrap();
    let mut inner = f.state.guard().unwrap();
    let row = &inner.vault().unwrap().book.accounts[1];
    assert_eq!(row.info.plan, crate::model::Plan::Free);
    assert_eq!(row.desktop.as_ref().unwrap().subscription_until, None);
    drop(inner);
    let mut upgraded = verified_for(&raw, "business");
    upgraded.subscription_until = Some(1900000000);
    store_sample(
        &f.state,
        &f.request(1),
        &f.request(1).check(&f.state, None).unwrap().proxy,
        upgraded,
    )
    .unwrap();
    let mut inner = f.state.guard().unwrap();
    let row = &inner.vault().unwrap().book.accounts[1];
    assert!(row.prefers_team());
    let obs = row.desktop.as_ref().unwrap();
    assert_eq!(obs.subscription_until, Some(1900000000));
    assert!(obs.subscription_check.is_none());
}

#[tokio::test]
async fn revoke_clears_only_the_selected_accounts_local_authorizations() {
    let f = Fixture::new("isolated-open");
    let mut r = f.request(1);
    r.action = Action::Revoke;
    let isolated = Runtime::isolated(&f.state, r.id);
    vault::write_atomic(&isolated.auth(), &session("bob", "w2")).unwrap();
    let history = isolated.home.join("history.jsonl");
    fs::write(&history, "fixture").unwrap();
    let other = Runtime::isolated(&f.state, f.ids[0]);
    vault::write_atomic(&other.auth(), &session("alice", "w1")).unwrap();
    f.job(&r).run().await.unwrap();
    assert_eq!(*f.mock.events.lock().unwrap(), ["inspect", "stop"]);
    assert!(!has_saved(&f.state, r.id));
    assert!(!isolated.auth().exists());
    assert_eq!(fs::read(history).unwrap(), b"fixture");
    assert_eq!(f.current(), session("alice", "w1"));
    assert_eq!(fs::read(other.auth()).unwrap(), session("alice", "w1"));
    f.job(&r).run().await.unwrap();
    assert_eq!(f.mock.events.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn freeze_removes_current_login_and_cache_and_thaw_cannot_restore_them() {
    let f = Fixture::new("ok");
    let id = f.ids[0];
    save(&cache(&f.state, id), id, &f.current()).unwrap();
    f.state.guard().unwrap().vault().unwrap().book.accounts[0]
        .info
        .availability = crate::Availability::Frozen;
    let mut r = f.request(0);
    assert!(r.check(&f.state, None).is_err());
    r.action = Action::RevokeFrozen;
    f.job(&r).run().await.unwrap();
    assert_eq!(*f.mock.events.lock().unwrap(), ["inspect", "stop"]);
    assert!(!f.mock.home.join("auth.json").exists());
    assert!(!has_saved(&f.state, id));
    assert!(has_saved(&f.state, f.ids[1]));
    f.state.guard().unwrap().vault().unwrap().book.accounts[0]
        .info
        .availability = crate::Availability::Available;
    assert!(f.job(&f.request(0)).run().await.is_err());
    assert_eq!(f.mock.events.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn revoke_leaves_busy_changed_or_conflicting_profiles_untouched() {
    for mode in [
        "busy", "rotate", "mismatch", "conflict", "cancel", "thaw", "locked",
    ] {
        let f = Fixture::new(mode);
        f.state.guard().unwrap().vault().unwrap().book.accounts[0]
            .info
            .availability = crate::Availability::Frozen;
        let mut r = f.request(0);
        r.action = Action::RevokeFrozen;
        let job = f.job(&r);
        let isolated = Runtime::isolated(&f.state, r.id);
        match mode {
            "mismatch" => vault::write_atomic(&isolated.auth(), &session("bob", "w2")).unwrap(),
            "conflict" => {
                let mut inner = f.state.guard().unwrap();
                inner.vault().unwrap().book.accounts[0].owner = Some(ownership::Owner {
                    user_id: "user-alice".into(),
                    workspace_id: Some("different".into()),
                    confirmed_at: 1,
                });
            }
            "cancel" => {
                job.attempt.cancel();
            }
            "thaw" => {
                f.state.guard().unwrap().vault().unwrap().book.accounts[0]
                    .info
                    .availability = crate::Availability::Available
            }
            "locked" => f.state.guard().unwrap().lock(),
            _ => {}
        }
        assert!(job.run().await.is_err(), "{mode}");
        if mode == "mismatch" {
            assert_eq!(fs::read(isolated.auth()).unwrap(), session("bob", "w2"));
        } else {
            assert_eq!(
                f.current(),
                session("alice", if mode == "rotate" { "newer" } else { "w1" }),
                "{mode}"
            );
            if mode != "rotate" {
                assert!(!f.mock.events.lock().unwrap().iter().any(|op| op == "stop"));
            }
        }
    }
}

#[tokio::test]
async fn background_freeze_never_focuses_or_exits_running_windows() {
    for mode in ["running", "closed"] {
        let f = Fixture::new(mode);
        f.state.guard().unwrap().vault().unwrap().book.accounts[0]
            .info
            .availability = crate::Availability::Frozen;
        let mut r = f.request(0);
        r.action = Action::RevokeFrozen;
        r.automatic = true;
        assert_eq!(f.job(&r).run().await.is_ok(), mode == "closed");
        assert_eq!(f.mock.home.join("auth.json").exists(), mode == "running");
        assert_eq!(*f.mock.events.lock().unwrap(), ["status"]);
    }
}

#[tokio::test]
async fn transient_window_detection_recovers_but_never_blindly_stops_a_window() {
    for mode in ["warming", "hidden", "ambiguous", "busy"] {
        let f = Fixture::new(mode);
        let before = f.current();
        let result = f.job(&f.request(1)).run().await;
        let events = f.mock.events.lock().unwrap();
        let count = |op: &str| events.iter().filter(|item| item.as_str() == op).count();
        assert_eq!(
            count("probe"),
            if matches!(mode, "warming" | "hidden") {
                3
            } else {
                1
            }
        );
        if mode == "warming" {
            result.unwrap();
            assert_eq!((count("stop"), count("launch")), (1, 1));
            assert_eq!(f.current(), session("bob", "w2"));
        } else {
            assert!(result.is_err());
            assert_eq!((count("stop"), count("launch")), (0, 0));
            assert_eq!(before, f.current());
        }
    }
}

#[tokio::test]
async fn repeated_gateway_failure_or_cancelled_recheck_cannot_stop_or_replace_the_session() {
    for cancel in [false, true] {
        let f = Fixture::new("gateway");
        let before = f.current();
        let r = f.request(1);
        let job = f.job(&r);
        let fail = if cancel {
            let (result, _) = tokio::join!(job.run(), async {
                while f.mock.events.lock().unwrap().is_empty() {
                    tokio::task::yield_now().await;
                }
                job.attempt.cancel();
            });
            result
        } else {
            job.run().await
        };
        assert_eq!(
            fail.unwrap_err(),
            if cancel {
                CANCEL
            } else {
                crate::desktop_monitor::GATEWAY
            }
        );
        assert_eq!(
            *f.mock.events.lock().unwrap(),
            vec!["check"; if cancel { 1 } else { 2 }]
        );
        assert_eq!(before, f.current());
    }
}

#[tokio::test]
async fn import_auth_checks_identity_before_saving_and_leaves_desktop_untouched() {
    let f = Fixture::new("ok");
    let mut req = f.request(1);
    req.action = Action::ImportAuth;
    let file = f.mock.home.join("import.json");
    let active = fs::read(f.mock.home.join("auth.json")).unwrap();
    let path = cache(&f.state, req.id);
    let before = fs::read(&path).unwrap();
    for bad in [b"{}".to_vec(), session("alice", "w1"), vec![0; 1_048_577]] {
        fs::write(&file, bad).unwrap();
        assert!(f.job(&req).run().await.is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
    }
    assert!(f.mock.events.lock().unwrap().is_empty());
    let raw = session("bob", "w2");
    fs::write(&file, &raw).unwrap();
    f.job(&req).run().await.unwrap();
    assert_eq!(&*f.mock.events.lock().unwrap(), &["check"]);
    assert_eq!(&*load(&path, req.id).unwrap(), &raw);
    assert_ne!(fs::read(path).unwrap(), raw);
    assert_eq!(fs::read(file).unwrap(), raw);
    assert_eq!(fs::read(f.mock.home.join("auth.json")).unwrap(), active);
}

#[tokio::test]
async fn cancelled_or_offline_import_preserves_cache() {
    for mode in ["cancel_picker", "offline"] {
        let f = Fixture::new(mode);
        let mut req = f.request(1);
        req.action = Action::ImportAuth;
        let path = cache(&f.state, req.id);
        let before = fs::read(&path).unwrap();
        fs::write(f.mock.home.join("import.json"), session("bob", "w2")).unwrap();
        assert!(f.job(&req).run().await.is_err());
        assert_eq!(fs::read(path).unwrap(), before);
        assert_eq!(
            f.mock.events.lock().unwrap().len(),
            usize::from(mode == "offline")
        );
    }
}

#[test]
fn account_egress_is_applied_to_launched_codex_child() {
    use crate::codex_proxy::{AccountEgress, Mode, ProxyPlan};
    let alias = Path::new(r"C:\Fake Apps\chatgpt-desktop.exe");
    let image = Path::new(r"C:\Fake Package\app\ChatGPT.exe");
    let root = tempfile::tempdir().unwrap();
    let state = AppState::new(root.path()).unwrap();
    let id = Uuid::new_v4();
    let runtime = Runtime::isolated(&state, id);
    let egress = AccountEgress {
        url: "http://user:pass@127.0.0.1:18001".into(),
        bypass: String::new(),
        label: String::new(),
        exit: None,
    };
    let plan = ProxyPlan::for_account(Mode::Off, Some(&egress)).unwrap();
    let command = runtime.launch_command(alias, image, Some(&plan)).unwrap();
    let cmd = command.as_std();
    let env: std::collections::HashMap<_, _> = cmd.get_envs().collect();
    assert_eq!(
        env[std::ffi::OsStr::new("HTTPS_PROXY")],
        Some(std::ffi::OsStr::new("http://user:pass@127.0.0.1:18001"))
    );
    assert_eq!(
        env[std::ffi::OsStr::new("NO_PROXY")],
        Some(std::ffi::OsStr::new("localhost,127.0.0.1,::1"))
    );
    let args = cmd
        .get_args()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    assert!(args
        .iter()
        .any(|arg| arg == "--proxy-server=http://127.0.0.1:18001"));
    assert!(!args.iter().any(|arg| arg.contains("user:pass")));
    assert!(args
        .iter()
        .any(|arg| arg == "--proxy-bypass-list=localhost;127.0.0.1"));
    assert!(args.iter().any(|arg| arg.starts_with("--user-data-dir=")));
}

#[tokio::test]
async fn switch_changes_identity_only_after_exit_and_rolls_back_with_the_previous_proxy() {
    for mode in ["rotate", "rollback", "ok"] {
        let f = Fixture::new(mode);
        let old = Uuid::new_v4().to_string();
        let target = Uuid::new_v4().to_string();
        crate::identity::write_installation_id(&f.mock.home, &old).unwrap();
        {
            let mut inner = f.state.guard().unwrap();
            let book = &mut inner.vault().unwrap().book;
            book.default_installation_id = Some(Uuid::new_v4().to_string());
            book.account_identity.insert(
                f.ids[1],
                crate::identity::AccountIdentity {
                    enabled: true,
                    installation_id: Some(target.clone()),
                    updated_at: None,
                },
            );
            for (id, host) in f.ids.into_iter().zip(["alice", "bob"]) {
                book.account_egress.insert(
                    id,
                    crate::codex_proxy::AccountEgress {
                        url: format!("http://{host}.test:8111"),
                        ..Default::default()
                    },
                );
            }
        }
        let result = f.job(&f.request(1)).run().await;
        assert_eq!(result.is_ok(), mode == "ok", "{mode}: {result:?}");
        assert_eq!(
            crate::identity::read_installation_id(&f.mock.home).unwrap(),
            Some(if mode == "ok" { target } else { old })
        );
    }
}

#[test]
fn reset_checks_isolated_owner_and_current_account_revision() {
    let f = Fixture::new("ok");
    let req = f.request(0);
    let auth = Runtime::isolated(&f.state, req.id).auth();
    fs::create_dir_all(auth.parent().unwrap()).unwrap();
    let check = || reset_target(&f.state, req.id, req.vault_generation, &req.edit_version);
    assert!(check().is_err());
    fs::write(&auth, session("bob", "w2")).unwrap();
    assert!(check().is_err());
    fs::write(&auth, session("alice", "w1")).unwrap();
    assert_eq!(check().unwrap().0, "alice@example.com");
    assert!(reset_target(&f.state, req.id, 0, "stale").is_err());
    assert!(reset_target(&f.state, req.id, 1, &req.edit_version).is_err());
    f.state.guard().unwrap().vault().unwrap().book.accounts[0]
        .info
        .availability = crate::Availability::Frozen;
    assert!(check().is_err());
}

#[tokio::test]
async fn fresh_switch_is_scoped_and_restores_the_profile_on_failure() {
    for mode in ["ok", "busy", "fresh-rollback", "rotate"] {
        let f = Fixture::new(mode);
        let runtime = f.mock.default_runtime(false).unwrap();
        let cookie = runtime.profile.directory().join("Network/Cookies");
        fs::create_dir_all(cookie.parent().unwrap()).unwrap();
        fs::write(&cookie, b"fixture").unwrap();
        let old = Uuid::new_v4().to_string();
        let assigned = Uuid::new_v4().to_string();
        crate::identity::write_installation_id(&runtime.home, &old).unwrap();
        f.state
            .guard()
            .unwrap()
            .vault()
            .unwrap()
            .book
            .account_identity
            .insert(
                f.ids[1],
                crate::identity::AccountIdentity {
                    enabled: true,
                    installation_id: Some(assigned.clone()),
                    updated_at: None,
                },
            );
        // Enabled new-identity accounts require a fixed egress for every
        // account-scoped entry; give the fixture one before switching.
        {
            let mut inner = f.state.guard().unwrap();
            let book = &mut inner.vault().unwrap().book;
            book.account_egress.insert(
                f.ids[1],
                crate::codex_proxy::AccountEgress {
                    url: "http://127.0.0.1:18001".into(),
                    ..Default::default()
                },
            );
        }
        let mut request = f.request(1);
        request.fresh = Some(FreshOptions {
            installation: true,
            cookies: true,
            ..Default::default()
        });
        let mut phase = SwitchPhase::default();
        let result = f.job(&request).run_tracked(&mut phase).await;
        let new = crate::identity::read_installation_id(&runtime.home)
            .unwrap()
            .unwrap();
        assert_eq!(result.is_ok(), mode == "ok", "{mode}: {result:?}");
        if mode == "ok" {
            assert_ne!(new, old);
            assert_ne!(new, assigned);
            assert!(!cookie.exists());
            assert!(result.unwrap().contains("安装标识尾号"));
            f.job(&f.request(1)).run().await.unwrap();
            assert_eq!(
                crate::identity::read_installation_id(&runtime.home)
                    .unwrap()
                    .unwrap(),
                new
            );
            f.job(&f.request(0)).run().await.unwrap();
            assert_eq!(
                crate::identity::read_installation_id(&runtime.home).unwrap(),
                Some(old)
            );
        } else {
            assert_eq!(new, old);
            assert_eq!(fs::read(&cookie).unwrap(), b"fixture");
            if mode == "fresh-rollback" {
                assert_eq!(phase, SwitchPhase::Restored);
            }
        }
    }
}

#[tokio::test]
async fn immediate_fresh_requires_idle_and_does_not_change_authorization() {
    for mode in ["running", "ok"] {
        let f = Fixture::new(mode);
        let before = f.current();
        let opts = FreshOptions {
            installation: true,
            ..Default::default()
        };
        assert!(fresh_closed_window(&f.state, &f.mock, 1, opts, None)
            .await
            .is_err());
        assert!(
            fresh_closed_window(&f.state, &f.mock, 0, FreshOptions::default(), None)
                .await
                .is_err()
        );
        let result = fresh_closed_window(&f.state, &f.mock, 0, opts, None).await;
        assert_eq!(result.is_ok(), mode == "ok");
        assert_eq!(f.current(), before);
        assert_eq!(f.mock.home.join("installation_id").exists(), mode == "ok");
        assert_eq!(*f.mock.events.lock().unwrap(), ["status"]);
    }
}

#[tokio::test]
async fn confirmed_cleanup_is_local_cumulative_and_atomic() {
    let options = FreshOptions {
        installation: true,
        cache: true,
        cookies: true,
        storage: true,
    };
    assert!(serde_json::from_value::<FreshOptions>(
        json!({"installation":true,"confirmedCleanup":"eraseHistory"})
    )
    .is_err());
    for mode in ["running", "isolated-open", "bad-id", "disconnect", "erase"] {
        let f = Fixture::new(mode);
        let isolated = Runtime::isolated(&f.state, f.ids[0]);
        let runtimes = [f.mock.default_runtime(false).unwrap(), isolated];
        for runtime in &runtimes {
            let home = &runtime.home;
            fs::create_dir_all(home.join("sessions")).unwrap();
            fs::create_dir_all(home.join("archived_sessions")).unwrap();
            fs::create_dir_all(home.join("log")).unwrap();
            fs::create_dir_all(runtime.profile.directory().join("logs")).unwrap();
            for file in [
                "sessions/session.jsonl",
                "archived_sessions/a",
                "history.jsonl",
                "log/a",
                "logs_2.sqlite-wal",
                "session_index.jsonl",
                "state_5.sqlite",
                "notes.txt",
            ] {
                fs::write(home.join(file), b"fixture").unwrap();
            }
            fs::write(home.join("config.toml"), b"# keep").unwrap();
        }
        fs::write(runtimes[1].auth(), session("alice", "w1")).unwrap();
        fs::write(root(&f.state).join("unrelated.dpapi"), b"keep").unwrap();
        if mode == "bad-id" {
            fs::write(f.mock.home.join("installation_id"), b"invalid").unwrap();
        }
        let high = if mode == "disconnect" {
            ConfirmedCleanup::Disconnect
        } else {
            ConfirmedCleanup::EraseHistory
        };
        assert!(fresh_closed_window(
            &f.state,
            &f.mock,
            0,
            FreshOptions {
                cookies: false,
                ..options
            },
            Some(high)
        )
        .await
        .is_err());
        let result = fresh_closed_window(&f.state, &f.mock, 0, options, Some(high)).await;
        let changed = matches!(mode, "erase" | "disconnect");
        assert_eq!(result.is_ok(), changed, "{mode}: {result:?}");
        assert_eq!(cache(&f.state, f.ids[1]).exists(), !changed);
        assert!(root(&f.state).join("unrelated.dpapi").is_file());
        for runtime in &runtimes {
            assert_eq!(runtime.auth().exists(), !changed);
            assert!(runtime.home.join("notes.txt").is_file());
            assert!(runtime.home.join("config.toml").is_file());
            for file in [
                "sessions",
                "archived_sessions",
                "history.jsonl",
                "log",
                "logs_2.sqlite-wal",
                "state_5.sqlite",
                "session_index.jsonl",
            ] {
                assert_eq!(
                    runtime.home.join(file).exists(),
                    mode != "erase",
                    "{mode}: {file}"
                );
            }
            assert_eq!(
                runtime.profile.directory().join("logs").exists(),
                mode != "erase"
            );
        }
    }
}

#[tokio::test]
async fn old_temporary_usage_is_recovered_once_and_survives_cleanup() {
    let f = Fixture::new("ok");
    let mut req = f.request(1);
    req.action = Action::FreshInstance;
    f.job(&req).run().await.unwrap();
    let id = req.id;
    let at = temporary_stamp(&f.state, id).unwrap();
    let dir = temporary_home(&f.state, id).join("sessions");
    fs::create_dir_all(&dir).unwrap();
    crate::usage_commands::recover_temporary(&f.state, 0).unwrap();
    assert!(!crate::health::temporary_known(&f.state, 0, id, at).unwrap());
    let row = json!({"timestamp":chrono::Utc::now().to_rfc3339(),"type":"token_usage_record","payload":{"response_id":"r_test","model":"gpt-6.1-terra","usage":{"input_tokens":400,"output_tokens":40}}});
    fs::write(dir.join("rollout-fixture.jsonl"), format!("{row}\n")).unwrap();
    crate::usage_commands::recover_temporary(&f.state, 0).unwrap();
    assert!(crate::health::temporary_known(&f.state, 0, id, at).unwrap());
    clear_temporary(&f.state, id, 0).unwrap();
    let (key, path) = f
        .state
        .guard()
        .unwrap()
        .vault()
        .unwrap()
        .ledger_store(&f.state.path)
        .unwrap();
    assert_eq!(
        crate::usage::Ledger::load(&key, &path)
            .unwrap()
            .request_times(at)[&id]
            .len(),
        1
    );
}

#[tokio::test]
async fn exit_cleanup_rechecks_owner_ticket_and_lock() {
    let f = Fixture::new("ok");
    let mut req = f.request(1);
    req.action = Action::FreshInstance;
    f.job(&req).run().await.unwrap();
    let id = req.id;
    let ticket = exit_ticket(&f.state, id).unwrap();
    let base = temporary_base(&f.state, id);
    let other = temporary_base(&f.state, f.ids[0]);
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join(TEMP_MARKER), f.ids[0].to_string()).unwrap();
    assert!(exit_ticket(&f.state, f.ids[0]).is_none());
    let running = Fixture::new("isolated-open");
    assert!(!cleanup_exited(&f.state, &running.mock, id, ticket)
        .await
        .unwrap());
    let lock = f.state.desktop_job.lock().await;
    assert!(!cleanup_exited(&f.state, &f.mock, id, ticket).await.unwrap());
    drop(lock);
    let next = Uuid::new_v4();
    fs::write(base.join(EXIT_TICKET), next.to_string()).unwrap();
    assert!(cleanup_exited(&f.state, &f.mock, id, ticket).await.unwrap());
    assert!(base.join("home").exists());
    assert!(cleanup_exited(&f.state, &f.mock, id, next).await.unwrap());
    assert!(!base.exists());
    assert!(other.exists());
    assert_eq!(f.current(), session("alice", "w1"));
}
