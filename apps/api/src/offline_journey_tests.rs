//! Deterministic integration, not real-JVM gameplay or installed-package proof.
//! Every install source comes over loopback HTTP and must pass the normal
//! downloader, managed-runtime, publication, queue and launch owners.

use super::{DesktopServices, TestInputs, fixture::Api, start_in_profile, start_profile_for_test};
use axial_minecraft::download::InstallTestEndpoints;
use axum::{
    Router,
    extract::{OriginalUri, State},
    http::{Method, StatusCode},
};
use serde_json::{Value, json};
use sha1::{Digest, Sha1};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Cursor, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    net::TcpListener,
    sync::{Mutex as Turn, MutexGuard, oneshot},
    task::JoinHandle,
};

const VERSION: &str = "axial-offline-fixture";
const COMPONENT: &str = "java-runtime-gamma";
const ASSET: &[u8] = b"real downloaded fixture asset";
const NATIVE: &[u8] = b"fixture native bytes, not an executable native library";
const PLAYER: &str = "FixturePlayer";
const LEFT_GAME_PROFILE: &str = "AXIAL_TEST_LEFT_GAME_PROFILE";
const LEFT_GAME_INSTANCE: &str = "AXIAL_TEST_LEFT_GAME_INSTANCE";
const GAME_LEASH: &str = "AXIAL_TEST_GAME_LEASH";
const CANARY: &[u8] = b"a user file that Axial must leave alone";
// Journey fixtures share this binary's process-wide physical-work owner, whose
// installed-version inspection refuses rather than waits while every worker is
// held. Each fixture holds this so one test's installs cannot refuse another's reads.
static PROCESS_WORK: Turn<()> = Turn::const_new(());

fn sha1(bytes: &[u8]) -> String {
    hex::encode(Sha1::digest(bytes))
}

fn archive(name: &str, bytes: &[u8]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    writer
        .start_file(name, zip::write::SimpleFileOptions::default())
        .unwrap();
    writer.write_all(bytes).unwrap();
    writer.finish().unwrap().into_inner()
}

fn java_relative_path() -> &'static str {
    if cfg!(target_os = "macos") {
        "jre.bundle/Contents/Home/bin/java"
    } else {
        "bin/java"
    }
}

fn native_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "libfixture.dylib"
    } else {
        "libfixture.so"
    }
}

fn fake_java() -> (Vec<u8>, Vec<u8>) {
    let python = std::process::Command::new("python3")
        .args(["-c", "import sys; print(sys.executable)"])
        .output()
        .expect("the existing acceptance fake Java fixture requires Python 3");
    assert!(
        python.status.success(),
        "Python 3 is required for the acceptance fixture"
    );
    let python = String::from_utf8(python.stdout).unwrap();
    let python = python.trim().replace('\'', "'\\''");
    let launcher =
        format!("#!/bin/sh\nexec '{python}' \"$(dirname \"$0\")/fake_java.py\" \"$@\"\n");
    let config = json!({
        "java_version":"17.0.12", "arch":std::env::consts::ARCH,
        "events":[
            {"stream":"stdout","text":"LWJGL Version: fixture\n"},
            {"stream":"stderr","text":"Fixture standard error\n"}
        ],
        "stall_ms":30000, "descendant_depth":1, "descendant_stall_ms":30000,
        "descendants_ignore_sigterm":true, "report_lifecycle":true
    });
    // Instrument only this downloaded fixture, never process-global test env.
    // Command checks execute inside the actual owned child after Java probing.
    let prelude = format!(
        r#"import json, os, pathlib, sys
os.environ["AXIAL_FAKE_JAVA"] = {config_literal}
if ("net.minecraft.client.main.Main" in sys.argv[1:] or "--fixture-descendant" in sys.argv[1:]) and os.environ.get("{GAME_LEASH}"):
    import socket, threading
    leash = socket.create_connection(("127.0.0.1", int(os.environ["{GAME_LEASH}"])), timeout=5)
    leash.settimeout(None)
    def end_with_the_test():
        try:
            leash.recv(1)
        except OSError:
            pass
        os._exit(0)
    threading.Thread(target=end_with_the_test, daemon=True).start()
if "net.minecraft.client.main.Main" in sys.argv[1:]:
    args = sys.argv[1:]
    def value(flag):
        return args[args.index(flag) + 1]
    assert value("--username") == "{PLAYER}"
    assert value("--version") == "{VERSION}"
    assert pathlib.Path(value("--gameDir")).resolve() == pathlib.Path.cwd().resolve()
    assert value("--assetIndex") == "fixture-assets"
    asset = pathlib.Path(value("--assetsDir")) / "objects" / "{asset_prefix}" / "{asset_hash}"
    assert asset.read_bytes() == {asset_literal}
    classpath = [pathlib.Path(part) for part in value("-cp").split(os.pathsep)]
    assert all(path.is_file() for path in classpath)
    assert any(path.name == "{VERSION}.jar" for path in classpath)
    assert any(path.name == "fixture-1.0.jar" for path in classpath)
    native = next(arg.split("=", 1)[1] for arg in args if arg.startswith("-Djava.library.path="))
    assert (pathlib.Path(native) / "{native}").read_bytes() == {native_literal}
    assert "net.minecraft.client.main.Main" in args
    heap_mb = int(next(arg[4:-1] for arg in args if arg.startswith("-Xmx") and arg.endswith("M")))
    print("Fixture heap MiB " + str(heap_mb), flush=True)
    print("Fixture command validated", flush=True)
"#,
        config_literal = serde_json::to_string(&config.to_string()).unwrap(),
        asset_prefix = &sha1(ASSET)[..2],
        asset_hash = sha1(ASSET),
        asset_literal = format!(
            "{}.encode()",
            serde_json::to_string(std::str::from_utf8(ASSET).unwrap()).unwrap()
        ),
        native = native_name(),
        native_literal = format!(
            "{}.encode()",
            serde_json::to_string(std::str::from_utf8(NATIVE).unwrap()).unwrap()
        ),
    );
    let helper = format!(
        "{prelude}\n{}",
        include_str!("../../../acceptance/support/fake_java.py")
    );
    (launcher.into_bytes(), helper.into_bytes())
}

fn provider_routes(
    base: &str,
    corrupt_client: bool,
    fabric_artifact_failure: bool,
) -> BTreeMap<String, Vec<u8>> {
    let mut routes = BTreeMap::new();
    let mut source = |path: &str, bytes: Vec<u8>| {
        let descriptor =
            json!({"url":format!("{base}{path}"),"size":bytes.len(),"sha1":sha1(&bytes)});
        assert!(routes.insert(format!("GET {path}"), bytes).is_none());
        descriptor
    };
    let client = source(
        "/artifacts/client.jar",
        archive("fixture-client.txt", b"fixture client"),
    );
    let library = source(
        "/artifacts/library.jar",
        archive("fixture-library.txt", b"fixture library"),
    );
    let native = source("/artifacts/natives.jar", archive(native_name(), NATIVE));
    let log = source(
        "/artifacts/log.xml",
        b"<Configuration status=\"WARN\"/>".to_vec(),
    );
    let asset_hash = sha1(ASSET);
    source(
        &format!("/assets/objects/{}/{asset_hash}", &asset_hash[..2]),
        ASSET.to_vec(),
    );
    let asset_index = source(
        "/assets/index.json",
        serde_json::to_vec(&json!({
            "objects":{"fixture/asset.txt":{"hash":asset_hash,"size":ASSET.len()}}
        }))
        .unwrap(),
    );
    let (java, helper) = fake_java();
    let java = source("/java-runtime/java", java);
    let helper = source("/java-runtime/fake_java.py", helper);
    let helper_path = java_relative_path().replace("/java", "/fake_java.py");
    let mut files = json!({
        (java_relative_path()):{"type":"file","executable":true,"downloads":{"raw":java}},
        (helper_path):{"type":"file","downloads":{"raw":helper}}
    });
    for (end, _) in java_relative_path().match_indices('/') {
        files[&java_relative_path()[..end]] = json!({"type":"directory"});
    }
    let runtime = source(
        "/java-runtime/component.json",
        serde_json::to_vec(&json!({"files":files})).unwrap(),
    );
    source(
        "/java-runtime/all.json",
        serde_json::to_vec(&json!({
            "mac-os-arm64":{(COMPONENT):[{"manifest":runtime}]},
            "mac-os":{(COMPONENT):[{"manifest":runtime}]},
            "linux":{(COMPONENT):[{"manifest":runtime}]},
            "linux-i386":{(COMPONENT):[{"manifest":runtime}]}
        }))
        .unwrap(),
    );
    let classifier = if cfg!(target_os = "macos") {
        "natives-macos"
    } else {
        "natives-linux"
    };
    let library_path = "org/axial/fixture/1.0/fixture-1.0.jar";
    let native_path = format!("org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3-{classifier}.jar");
    let mut library = library;
    library["path"] = json!(library_path);
    let mut native = native;
    native["path"] = json!(native_path);
    let mut log = log;
    log["id"] = json!("fixture-log.xml");
    let mut asset_index = asset_index;
    asset_index["id"] = json!("fixture-assets");
    asset_index["totalSize"] = json!(ASSET.len());
    let version = source("/versions/fixture.json", serde_json::to_vec(&json!({
        "id":VERSION,"type":"release","mainClass":"net.minecraft.client.main.Main",
        "time":"2024-01-01T00:00:00Z","releaseTime":"2024-01-01T00:00:00Z",
        "javaVersion":{"component":COMPONENT,"majorVersion":17},
        "downloads":{"client":client},"assetIndex":asset_index,"assets":"fixture-assets",
        "logging":{"client":{"file":log,"argument":"-Dlog4j.configurationFile=${path}","type":"log4j2-xml"}},
        "arguments":{
            "jvm":["-Djava.library.path=${natives_directory}","-cp","${classpath}"],
            "game":["--username","${auth_player_name}","--version","${version_name}",
                "--gameDir","${game_directory}","--assetsDir","${assets_root}",
                "--assetIndex","${assets_index_name}","--uuid","${auth_uuid}",
                "--accessToken","${auth_access_token}","--userType","${user_type}"]
        },
        "libraries":[
            {"name":"org.axial:fixture:1.0","downloads":{"artifact":library}},
            {"name":"org.lwjgl:lwjgl:3.3.3","natives":{"osx":classifier,"linux":classifier},
                "downloads":{"classifiers":{(classifier):native}}}
        ]
    })).unwrap());
    source(
        "/version_manifest_v2.json",
        serde_json::to_vec(&json!({
            "latest":{"release":VERSION,"snapshot":VERSION},
            "versions":[{"id":VERSION,"type":"release","url":version["url"],"sha1":version["sha1"],
                "time":"2024-01-01T00:00:00Z","releaseTime":"2024-01-01T00:00:00Z"}]
        }))
        .unwrap(),
    );
    if corrupt_client {
        // Change one byte after all parent metadata has committed to its digest.
        routes.get_mut("GET /artifacts/client.jar").unwrap()[0] ^= 1;
    }
    if fabric_artifact_failure {
        let proof = json!({
            "loader":{"version":"0.16.14","stable":true,"maven":"net.fabricmc:fabric-loader:0.16.14"},
            "intermediary":{"version":VERSION,"maven":format!("net.fabricmc:intermediary:{VERSION}")},
            "launcherMeta":{"mainClass":{"client":"net.fabricmc.loader.impl.launch.knot.KnotClient"}}
        });
        let profile = json!({
            "id":format!("fabric-loader-0.16.14-{VERSION}"),"inheritsFrom":VERSION,"type":"release",
            "mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient",
            "libraries":[
                {"name":"net.fabricmc:fabric-loader:0.16.14","downloads":{"artifact":{
                    "path":"net/fabricmc/fabric-loader/0.16.14/fabric-loader-0.16.14.jar",
                    "url":format!("{base}/artifacts/fabric-loader.jar")
                }}},
                {"name":format!("net.fabricmc:intermediary:{VERSION}"),"downloads":{"artifact":{
                    "path":format!("net/fabricmc/intermediary/{VERSION}/intermediary-{VERSION}.jar"),
                    "url":format!("{base}/artifacts/intermediary.jar")
                }}}
            ]
        });
        for (path, value) in [
            (
                format!("/v2/versions/loader/{VERSION}"),
                json!([proof.clone()]),
            ),
            (format!("/v2/versions/loader/{VERSION}/0.16.14"), proof),
            (
                format!("/v2/versions/loader/{VERSION}/0.16.14/profile/json"),
                profile,
            ),
        ] {
            assert!(
                routes
                    .insert(format!("GET {path}"), serde_json::to_vec(&value).unwrap())
                    .is_none()
            );
        }
        for (jar, name, bytes) in [
            (
                "fabric-loader",
                "net/fabricmc/loader/impl/launch/knot/KnotClient.class",
                b"fixture loader class".as_slice(),
            ),
            (
                "intermediary",
                "fixture-intermediary.txt",
                b"fixture intermediary",
            ),
        ] {
            let bytes = archive(name, bytes);
            let path = format!("GET /artifacts/{jar}.jar");
            routes.insert(format!("{path}.sha1"), sha1(&bytes).into_bytes());
            routes.insert(path, bytes);
        }
        let jar = fixture_mod();
        let hash = hex::encode(sha2::Sha512::digest(&jar));
        // The file of one of them cannot be loaded.
        for (project, file) in [("works", "fixture-mod.jar"), ("missing", "missing.jar")] {
            let version = json!([{
                "project_id":project,"id":format!("{project}-1"),"name":"Release",
                "version_number":"1","version_type":"release",
                "game_versions":[VERSION],"loaders":["fabric"],"dependencies":[],
                "files":[{"filename":file,"size":jar.len(),"primary":true,
                    "url":format!("{base}/artifacts/{file}"),"hashes":{"sha512":hash}}]
            }]);
            let path = format!("GET /content/project/{project}/version");
            routes.insert(path, serde_json::to_vec(&version).unwrap());
            let known = json!([{"id":project,"title":project,"project_type":"mod","icon_url":""}]);
            let path = format!("GET /content/projects?ids=%5B%22{project}%22%5D");
            routes.insert(path, serde_json::to_vec(&known).unwrap());
        }
        routes.insert("GET /artifacts/fixture-mod.jar".into(), jar);
    }
    routes
}

fn fixture_mod() -> Vec<u8> {
    archive(
        "fabric.mod.json",
        br#"{"schemaVersion":1,"id":"fixture-mod","version":"1.0.0"}"#,
    )
}

#[derive(Clone)]
struct ProviderState {
    routes: Arc<BTreeMap<String, Vec<u8>>>,
    fabric_artifact_failure: Arc<std::sync::atomic::AtomicBool>,
    requests: Arc<Mutex<Vec<String>>>,
    client_hold: tokio::sync::watch::Sender<bool>,
    client_held: Arc<tokio::sync::Notify>,
}

struct Provider {
    base: String,
    state: ProviderState,
    stop: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

impl Provider {
    async fn open_profile(&self, profile: &Path) -> DesktopServices {
        // Early downloads and the download cache pause while the host is busy.
        axial_resource::process_physical_work().ignore_pressure_for_test();
        let inputs = TestInputs {
            endpoints: Some(self.endpoints()),
            content: Some(format!("{}/content/", self.base)),
        };
        start_profile_for_test(profile.to_owned(), inputs)
            .await
            .unwrap()
    }

    fn seed_catalog(&self, library: &Path) -> Vec<u8> {
        // The catalog uses the production URL policy even with a loopback install provider.
        let mut manifest: Value =
            serde_json::from_slice(&self.state.routes["GET /version_manifest_v2.json"]).unwrap();
        manifest["versions"][0]["url"] =
            json!("https://piston-meta.mojang.com/axial-offline-fixture.json");
        let bytes = serde_json::to_vec(&manifest).unwrap();
        axial_minecraft::manifest::keep(library, &bytes).unwrap();
        bytes
    }

    async fn start() -> Self {
        Self::start_with_sources(false, false).await
    }

    async fn start_with_corrupt_client() -> Self {
        Self::start_with_sources(true, false).await
    }

    async fn start_with_broken_fabric() -> Self {
        Self::start_with_sources(false, true).await
    }

    async fn start_with_sources(corrupt_client: bool, fabric_artifact_failure: bool) -> Self {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let state = ProviderState {
            routes: Arc::new(provider_routes(
                &base,
                corrupt_client,
                fabric_artifact_failure,
            )),
            fabric_artifact_failure: Arc::new(std::sync::atomic::AtomicBool::new(
                fabric_artifact_failure,
            )),
            requests: Arc::new(Mutex::new(Vec::new())),
            client_hold: tokio::sync::watch::channel(false).0,
            client_held: Arc::new(tokio::sync::Notify::new()),
        };
        let router = Router::new()
            .fallback(
                |State(state): State<ProviderState>,
                 method: Method,
                 OriginalUri(uri): OriginalUri| async move {
                    use axum::response::IntoResponse;

                    let is_project = uri.path().starts_with("/content/project/");
                    let asked = if is_project {
                        uri.path().into()
                    } else {
                        uri.to_string()
                    };
                    let key = format!("{method} {asked}");
                    state.requests.lock().unwrap().push(key.clone());
                    if key == "GET /artifacts/intermediary.jar"
                        && state
                            .fabric_artifact_failure
                            .load(std::sync::atomic::Ordering::SeqCst)
                    {
                        return (
                            StatusCode::SERVICE_UNAVAILABLE,
                            b"fixture unavailable".to_vec(),
                        )
                            .into_response();
                    }
                    if key == "GET /artifacts/client.jar" && *state.client_hold.borrow() {
                        let bytes = state.routes[&key].clone();
                        let size = bytes.len();
                        let mut gate = state.client_hold.subscribe();
                        let body = axum::body::Body::from_stream(async_stream::stream! {
                            state.client_held.notify_one();
                            let _ = gate.wait_for(|held| !held).await;
                            yield Ok::<_, std::io::Error>(bytes);
                        });
                        return axum::response::Response::builder()
                            .status(StatusCode::OK)
                            .header("content-length", size)
                            .body(body)
                            .unwrap();
                    }
                    match state.routes.get(&key) {
                        Some(bytes) => (StatusCode::OK, bytes.clone()).into_response(),
                        None => (
                            StatusCode::NOT_IMPLEMENTED,
                            b"unmatched fixture request".to_vec(),
                        )
                            .into_response(),
                    }
                },
            )
            .with_state(state.clone());
        let (stop, stopped) = oneshot::channel();
        let task = tokio::spawn(async move {
            axum::serve(listener, router)
                .with_graceful_shutdown(async {
                    let _ = stopped.await;
                })
                .await
                .unwrap();
        });
        Self {
            base,
            state,
            stop: Some(stop),
            task,
        }
    }

    fn endpoints(&self) -> InstallTestEndpoints {
        InstallTestEndpoints::from_loopback_base_url(&self.base).unwrap()
    }

    fn assert_every_file_was_loaded(&self) {
        let requests = self.state.requests.lock().unwrap();
        let requests: BTreeSet<_> = requests.iter().collect();
        assert_eq!(requests, self.state.routes.keys().collect());
    }

    async fn shutdown(mut self) {
        self.stop.take().unwrap().send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(5), &mut self.task)
            .await
            .unwrap()
            .unwrap();
    }
}

impl Drop for Provider {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn temporary_profile() -> tempfile::TempDir {
    tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap()
}

/// Axial with an own profile, beside a server that offers one small game.
struct Journey {
    services: DesktopServices,
    api: Api,
    provider: Provider,
    temporary: tempfile::TempDir,
    _alone: MutexGuard<'static, ()>,
}

impl Journey {
    async fn start(provider: Provider) -> Self {
        let alone = PROCESS_WORK.lock().await;
        let temporary = temporary_profile();
        let services = provider
            .open_profile(&temporary.path().join("profile"))
            .await;
        let api = Api::new(&services);
        api.post("/api/v1/accounts/offline", json!({"username":PLAYER}))
            .await;
        api.put("/api/v1/config", json!({"performance_mode":"vanilla"}))
            .await;
        Self {
            services,
            api,
            provider,
            temporary,
            _alone: alone,
        }
    }

    async fn reopen(self) -> Self {
        close(self.services).await;
        let profile = self.temporary.path().join("profile");
        let services = self.provider.open_profile(&profile).await;
        Self {
            api: Api::new(&services),
            services,
            ..self
        }
    }

    async fn close(self) {
        close(self.services).await;
        self.provider.shutdown().await;
    }

    async fn install(&self) {
        let accepted = self
            .api
            .post(
                "/api/v1/install/queue",
                json!({"kind":"vanilla","version_id":VERSION}),
            )
            .await;
        let terminal = finished_install(&self.api, &accepted).await;
        assert_eq!(terminal["outcome"], "succeeded", "{terminal}");
    }

    async fn is_installed(&self, version: &str) -> bool {
        let pin = self.services.library.admit().unwrap();
        self.services
            .installs
            .ready_version(&pin, version)
            .await
            .is_ok()
    }

    async fn create(&self, mut instance: Value) -> String {
        instance["selection_id"] = json!(format!("vanilla|{VERSION}"));
        let created = self.api.post("/api/v1/instances", instance).await;
        created["id"].as_str().unwrap().to_owned()
    }

    async fn play_and_stop(&self, instance: &str) -> String {
        let session = play(&self.api, instance).await;
        let processes = running_game(&self.api, &session).await;
        stop_game(&self.api, &session, &processes).await;
        session
    }

    fn library(&self) -> PathBuf {
        let pin = self.services.library.admit().unwrap();
        pin.read_projection().unwrap()
    }

    fn game_folder(&self, instance: &str) -> PathBuf {
        let registry = self.services.instances.registry();
        let record = registry.get_live(&instance.parse().unwrap()).unwrap();
        self.library()
            .join("instances")
            .join(record.instance.id.as_str())
    }

    fn java(&self) -> PathBuf {
        self.services
            .installs
            .runtime_cache()
            .root()
            .join(COMPONENT)
    }

    fn requests(&self) -> Vec<String> {
        self.provider.state.requests.lock().unwrap().clone()
    }
}

async fn open(profile: &Path) -> DesktopServices {
    start_in_profile(profile.to_owned(), None).await.unwrap()
}

async fn close(services: DesktopServices) {
    services.server.shutdown().await.unwrap();
}

async fn finished_install(api: &Api, accepted: &Value) -> Value {
    let id = accepted["started_install"]["install_id"].as_str().unwrap();
    let mut events = api.events().await;
    events
        .until("installs", |installs| installs["active"].is_null())
        .await;
    let terminal = api.install_status(id).await;
    assert_eq!(terminal["done"], true, "{terminal}");
    terminal
}

/// The instance as the interface sees it, once it can or cannot be played.
async fn row(api: &Api, instance: &str, action: &str) -> Value {
    let find = |library: &Value| {
        let rows = library["instances"].as_array().unwrap();
        rows.iter().find(|row| row["id"] == instance).cloned()
    };
    let shows = |row: Value| row["launch_action"]["primary_action"] == action;
    let mut events = api.events().await;
    let library = events
        .until("library", |library| find(library).is_some_and(shows))
        .await;
    find(&library).unwrap()
}

async fn play(api: &Api, instance: &str) -> String {
    row(api, instance, "launch").await;
    let request = json!({"instance_id":instance,"intent_key":uuid::Uuid::new_v4().to_string()});
    let session = api.post("/api/v1/launch", request.clone()).await["session_id"].clone();
    let repeated = api.post("/api/v1/launch", request).await;
    assert_eq!(repeated["session_id"], session);
    session.as_str().unwrap().to_owned()
}

async fn refused_play(api: &Api, instance: &str) -> Value {
    let request = Some(json!({"instance_id":instance}));
    let (status, body) = api
        .response(reqwest::Method::POST, "/api/v1/launch", request)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    body
}

/// The game and the process that it started, once both run and all was said.
async fn running_game(api: &Api, session: &str) -> BTreeSet<u64> {
    api.events()
        .await
        .until("sessions", |sessions| {
            let game = game(sessions, session);
            assert_ne!(game["phase"], "exited", "{game}");
            game["phase"] == "running" && game["process_alive"] == true
        })
        .await;
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let logs = api.get(&format!("/api/v1/launch/{session}/logs")).await;
            let lines = logs["entries"].as_array().unwrap();
            let said = |source: &str, text: &str| {
                let mut lines = lines.iter();
                lines.any(|line| {
                    line["source"] == source && line["text"].as_str().unwrap().contains(text)
                })
            };
            let processes: BTreeSet<_> = lines
                .iter()
                .filter_map(|line| line["text"].as_str()?.strip_prefix("AXIAL_FAKE_JAVA "))
                .map(|line| serde_json::from_str::<Value>(line).unwrap())
                .filter(|line| line["event"] == "started")
                .map(|line| line["pid"].as_u64().unwrap())
                .collect();
            if said("stdout", "LWJGL Version: fixture")
                && said("stdout", "Fixture command validated")
                && said("stderr", "Fixture standard error")
                && processes.len() == 2
            {
                return processes;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the game must start")
}

async fn stop_game(api: &Api, session: &str, processes: &BTreeSet<u64>) {
    api.post(&format!("/api/v1/launch/{session}/kill"), json!({}))
        .await;
    let sessions = api
        .events()
        .await
        .until("sessions", |sessions| {
            game(sessions, session)["phase"] == "exited"
        })
        .await;
    let stopped = game(&sessions, session);
    assert_eq!(stopped["tree_settled"], true, "{stopped}");
    assert_eq!(stopped["output_drained"], true, "{stopped}");
    assert_eq!(stopped["boot_observed"], true, "{stopped}");
    assert_eq!(
        stopped["outcome"]["reason"], "launcher_stopped",
        "{stopped}"
    );
    assert_fixture_processes_gone(processes).await;
}

fn game<'a>(sessions: &'a Value, session: &str) -> &'a Value {
    let mut sessions = sessions.as_array().unwrap().iter();
    sessions
        .find(|entry| entry["session_id"] == session)
        .unwrap()
}

async fn assert_fixture_processes_gone(processes: &BTreeSet<u64>) {
    let gone = tokio::time::timeout(Duration::from_secs(5), tokio::process::Command::new("python3")
        .args(["-c", "import os, sys\nfor pid in sys.argv[1:]:\n    try: os.kill(int(pid), 0)\n    except ProcessLookupError: continue\n    raise SystemExit('fixture process remains alive: ' + pid)\n"])
        .args(processes.iter().map(u64::to_string)).kill_on_drop(true).output()
    ).await.expect("bounded fixture process check").unwrap();
    assert!(
        gone.status.success(),
        "{}",
        String::from_utf8_lossy(&gone.stderr)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_game_is_installed_played_and_stopped_again_after_a_restart() {
    let journey = Journey::start(Provider::start().await).await;
    let api = &journey.api;
    assert!(!journey.is_installed(VERSION).await);
    journey.install().await;
    assert!(journey.is_installed(VERSION).await);
    let instance = journey
        .create(json!({"name":"Offline journey","max_memory_mb":2048}))
        .await;
    let save = journey.game_folder(&instance).join("saves/user-level.dat");
    std::fs::create_dir_all(save.parent().unwrap()).unwrap();
    std::fs::write(&save, CANARY).unwrap();
    let first = journey.play_and_stop(&instance).await;
    let report = api.get(&format!("/api/v1/launch/reports/{first}")).await;
    assert_eq!(report["scenario"]["requested_memory_mb"], 2048);

    // Nobody plays under a name they did not choose.
    let accounts = api.get("/api/v1/accounts").await;
    let account = accounts["accounts"][0]["account_id"].as_str().unwrap();
    let account = format!("/api/v1/accounts/{account}");
    let left = api.request(reqwest::Method::DELETE, &account, None).await;
    assert_eq!(left["accounts"], json!([]));
    let play = json!({"instance_id":instance});
    let (status, refused) = api
        .response(reqwest::Method::POST, "/api/v1/launch", Some(play))
        .await;
    assert_eq!(status, reqwest::StatusCode::CONFLICT);
    assert_eq!(refused["code"], "no_account");
    api.post("/api/v1/accounts/offline", json!({"username":PLAYER}))
        .await;
    let second = journey.play_and_stop(&instance).await;
    assert_ne!(first, second);
    journey.provider.assert_every_file_was_loaded();

    let requests = journey.requests();
    let journey = journey.reopen().await;
    let api = &journey.api;
    let kept = api.get(&format!("/api/v1/launch/reports/{first}")).await;
    assert_eq!(kept, report);
    let accounts = api.get("/api/v1/accounts").await;
    assert_eq!(accounts["accounts"][0]["display_name"], PLAYER);
    journey.play_and_stop(&instance).await;
    assert_eq!(journey.requests(), requests, "nothing is loaded again");
    assert_eq!(std::fs::read(save).unwrap(), CANARY);
    journey.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn play_brings_its_own_java_back_but_leaves_a_chosen_one_alone() {
    let journey = Journey::start(Provider::start().await).await;
    journey.install().await;
    let instance = journey.create(json!({"name":"Missing Java"})).await;
    row(&journey.api, &instance, "launch").await;
    let java = journey.java();
    let executable = java.join(java_relative_path());
    let original = std::fs::read(&executable).unwrap();
    std::fs::remove_dir_all(&java).unwrap();
    let journey = journey.reopen().await;
    let api = &journey.api;
    journey.play_and_stop(&instance).await;
    assert_eq!(std::fs::read(&executable).unwrap(), original);

    let before = journey.requests().len();
    let mut changed = original.clone();
    changed[0] ^= 1;
    std::fs::remove_file(&executable).unwrap();
    std::fs::write(&executable, &changed).unwrap();
    journey.play_and_stop(&instance).await;
    assert_eq!(std::fs::read(&executable).unwrap(), original);
    assert_eq!(
        journey.requests()[before..],
        [
            "GET /java-runtime/all.json",
            "GET /java-runtime/component.json",
            "GET /java-runtime/java",
        ]
    );

    // From here on nothing may start, be loaded or be repaired.
    let requests = journey.requests();
    let sessions = api.state("sessions").await;
    let folder = journey.temporary.path();
    let missing = folder.join("missing-java");
    let broken = folder.join("broken-java");
    std::fs::write(&broken, format!("#!{}\n", missing.display())).unwrap();
    std::fs::set_permissions(&broken, std::fs::Permissions::from_mode(0o755)).unwrap();
    let data = folder.join("java-data");
    std::fs::write(&data, CANARY).unwrap();
    for (chosen, message) in [
        (&missing, "The selected Java executable is missing."),
        (&broken, "The selected Java executable could not run."),
        (
            &data,
            "The selected Java file is not an executable regular file.",
        ),
    ] {
        api.put("/api/v1/config", json!({"java_path_override":chosen}))
            .await;
        assert_eq!(
            refused_play(api, &instance).await,
            json!({"code":"runtime_unavailable","error":message})
        );
    }
    api.put("/api/v1/config", json!({"java_path_override":""}))
        .await;
    row(api, &instance, "launch").await;
    assert_eq!(api.state("sessions").await, sessions);
    assert_eq!(journey.requests(), requests);
    journey.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn settings_changed_while_playing_count_from_the_next_start() {
    let journey = Journey::start(Provider::start().await).await;
    let api = &journey.api;
    journey.install().await;
    let instance = journey
        .create(json!({"name":"Playing edit","max_memory_mb":768,"min_memory_mb":256}))
        .await;
    let path = format!("/api/v1/instances/{instance}");
    let first = play(api, &instance).await;
    let processes = running_game(api, &first).await;
    let renamed = api.put(&path, json!({"name":"Renamed"})).await;
    assert!(!renamed["last_played_at"].as_str().unwrap().is_empty());
    let edited = api.put(&path, json!({"max_memory_mb":1024})).await;
    assert_eq!(edited["last_played_at"], renamed["last_played_at"]);
    let removal = format!("{path}?keep_files=false");
    let (deletion, _) = api.response(reqwest::Method::DELETE, &removal, None).await;
    assert_eq!(deletion, StatusCode::CONFLICT);
    assert_eq!(
        game(&api.state("sessions").await, &first)["phase"],
        "running"
    );
    stop_game(api, &first, &processes).await;

    let journey = journey.reopen().await;
    let kept = row(&journey.api, &instance, "launch").await;
    assert_eq!(kept["name"], "Renamed");
    assert_eq!(kept["max_memory_mb"], 1024);
    let second = journey.play_and_stop(&instance).await;
    for (session, heap) in [(first, 768), (second, 1024)] {
        let report = journey.services.reports.get(&session).unwrap().unwrap();
        assert_eq!(report.scenario.requested_memory_mb, Some(heap));
        let started_with = format!("Fixture heap MiB {heap}");
        assert!(report.logs.iter().any(|line| line.text == started_with));
    }
    journey.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn play_leaves_damaged_game_files_to_an_installation() {
    let journey = Journey::start(Provider::start().await).await;
    let api = &journey.api;
    journey.install().await;
    let instance = journey.create(json!({"name":"Damaged files"})).await;
    let requests = journey.requests();
    let library = journey.library();
    let asset = sha1(ASSET);
    let metadata = format!("versions/{VERSION}/{VERSION}.json");
    for file in [
        metadata.as_str(),
        &format!("versions/{VERSION}/{VERSION}.jar"),
        "libraries/org/axial/fixture/1.0/fixture-1.0.jar",
        "assets/log_configs/fixture-log.xml",
        "assets/indexes/fixture-assets.json",
        &format!("assets/objects/{}/{asset}", &asset[..2]),
    ] {
        let path = library.join(file);
        let original = std::fs::read(&path).unwrap();
        let mut changed = original.clone();
        changed[0] ^= 1;
        for damage in ["changed", "missing"] {
            // Whether each of the many assets is whole is not read at Play.
            if damage == "changed" && file.contains("objects") {
                continue;
            }
            std::fs::remove_file(&path).unwrap();
            if damage == "changed" {
                std::fs::write(&path, &changed).unwrap();
            }
            // Until somebody looked at the files, they count as installed.
            row(api, &instance, "launch").await;
            let refusal = refused_play(api, &instance).await;
            assert_eq!(refusal["code"], "install_unavailable", "{damage} {file}");
            row(api, &instance, "install").await;
            let left = std::fs::read(&path).ok();
            assert_eq!(left, (damage == "changed").then(|| changed.clone()));
            std::fs::write(&path, &original).unwrap();
            // They are right again, so nothing has to be loaded.
            journey.install().await;
        }
    }
    let client = library.join(format!("versions/{VERSION}/{VERSION}.jar"));
    let mode = |mode| {
        std::fs::set_permissions(&client, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    // Its new date makes Play read it again.
    std::fs::write(&client, std::fs::read(&client).unwrap()).unwrap();
    mode(0o000);
    let refusal = refused_play(api, &instance).await;
    assert_eq!(
        refusal["error"],
        axial_fs::FileTrouble::NotAllowed.to_string()
    );
    row(api, &instance, "launch").await;
    mode(0o644);
    assert_eq!(journey.requests(), requests);
    journey.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_broken_foreign_version_stops_nothing_and_stays_as_it_is() {
    let journey = Journey::start(Provider::start().await).await;
    journey.install().await;
    let foreign = journey.library().join("versions/foreign");
    std::fs::create_dir(&foreign).unwrap();
    std::fs::write(foreign.join("foreign.json"), b"{not a version\n").unwrap();
    let instance = journey.create(json!({"name":"Beside a broken one"})).await;
    let journey = journey.reopen().await;
    journey.play_and_stop(&instance).await;
    assert_eq!(
        std::fs::read(foreign.join("foreign.json")).unwrap(),
        b"{not a version\n"
    );
    journey.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_instance_is_kept_when_its_installation_is_refused() {
    let journey = Journey::start(Provider::start().await).await;
    journey.provider.seed_catalog(&journey.library());
    let refuse = "CREATE TRIGGER full BEFORE INSERT ON install_queue
        BEGIN SELECT RAISE(ABORT, 'full'); END;";
    let storage = journey.services.instances.registry().storage();
    storage
        .transaction(|db| -> Result<(), axial_app::storage::StorageError> {
            Ok(db.execute_batch(refuse)?)
        })
        .unwrap();
    let created = journey
        .api
        .post(
            "/api/v1/instances",
            json!({"name":"Not installed","selection_id":format!("vanilla|{VERSION}")}),
        )
        .await;
    assert_eq!(
        created["view_model"]["state_id"],
        "created_install_unavailable"
    );
    let instance = created["id"].as_str().unwrap().to_owned();
    let save = journey.game_folder(&instance).join("saves/user-level.dat");
    std::fs::write(&save, CANARY).unwrap();
    let journey = journey.reopen().await;
    let library = journey.api.state("library").await;
    assert_eq!(library["instances"][0]["id"], instance, "{library}");
    assert_eq!(std::fs::read(save).unwrap(), CANARY);
    assert_eq!(journey.requests(), [""; 0]);
    journey.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_installation_goes_on_after_axial_was_closed() {
    let journey = Journey::start(Provider::start().await).await;
    let state = journey.provider.state.clone();
    state.client_hold.send_replace(true);
    let accepted = journey
        .api
        .post(
            "/api/v1/install/queue",
            json!({"kind":"vanilla","version_id":VERSION}),
        )
        .await;
    tokio::time::timeout(Duration::from_secs(10), state.client_held.notified())
        .await
        .unwrap();
    let journey = journey.reopen().await;
    assert!(!journey.is_installed(VERSION).await);
    state.client_hold.send_replace(false);
    let terminal = finished_install(&journey.api, &accepted).await;
    assert_eq!(terminal["outcome"], "succeeded", "{terminal}");
    assert!(journey.is_installed(VERSION).await);
    journey.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_loader_is_installed_later_without_loading_the_game_again() {
    use axial_minecraft::loaders::{LoaderComponentId, build_id_for, installed_version_id_for};

    let fabric = LoaderComponentId::Fabric;
    let loader = installed_version_id_for(fabric, VERSION, "0.16.14").unwrap();
    let request = json!({
        "kind":"loader","component_id":"net.fabricmc.fabric-loader",
        "build_id":build_id_for(fabric, VERSION, "0.16.14")
    });
    let journey = Journey::start(Provider::start_with_broken_fabric().await).await;
    let accepted = journey
        .api
        .post("/api/v1/install/queue", request.clone())
        .await;
    let failed = finished_install(&journey.api, &accepted).await;
    assert_eq!(failed["outcome"], "failed", "{failed}");
    assert!(!journey.is_installed(&loader).await);
    let installs = journey.api.state("installs").await;
    assert_eq!(installs["failures"][0]["install_id"], failed["install_id"]);
    let requests = journey.requests();

    let journey = journey.reopen().await;
    assert_eq!(journey.requests(), requests);
    let broken = &journey.provider.state.fabric_artifact_failure;
    broken.store(false, std::sync::atomic::Ordering::SeqCst);
    let accepted = journey
        .api
        .post("/api/v1/install/queue/retry", request)
        .await;
    let terminal = finished_install(&journey.api, &accepted).await;
    assert_eq!(terminal["outcome"], "succeeded", "{terminal}");
    let client = "GET /artifacts/client.jar";
    let requests = journey.requests();
    assert_eq!(requests.iter().filter(|key| *key == client).count(), 1);

    let journey = journey.reopen().await;
    assert!(journey.is_installed(&loader).await);
    journey.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_plain_instance_gets_a_mod_with_its_loader_or_stays_as_it_is() {
    use axial_minecraft::loaders::{LoaderComponentId, installed_version_id_for};

    let loader = installed_version_id_for(LoaderComponentId::Fabric, VERSION, "0.16.14").unwrap();
    let journey = Journey::start(Provider::start_with_broken_fabric().await).await;
    journey.install().await;
    let id = journey
        .create(json!({"name":"Plain","max_memory_mb":3072}))
        .await;
    let game = journey.game_folder(&id);
    std::fs::write(game.join("options.txt"), b"fov:0.5").unwrap();
    std::fs::create_dir_all(game.join("saves/World")).unwrap();
    std::fs::write(game.join("saves/World/level.dat"), CANARY).unwrap();
    let registry = journey.services.instances.registry();
    let before = registry.get_live(&id.parse().unwrap()).unwrap().instance;
    let add = |project: &str| {
        json!({
            "instance_id":id,"label":"Fixture mod","new_game":loader,
            "selections":[{"canonical_id":format!("modrinth:{project}"),"kind":"mod"}]
        })
    };
    let settled = |journey: &Journey, accepted: Value| {
        let (api, mut changes) = (
            journey.services.installs.clone(),
            journey.services.installs.subscribe().1,
        );
        async move {
            let is_done = |queue: &axial_app::install::model::InstallQueueStateResponse| {
                queue.active.is_none() && queue.items.is_empty()
            };
            let waited = tokio::time::timeout(Duration::from_secs(30), changes.wait_for(is_done));
            waited.await.unwrap().unwrap();
            let id = accepted["started_install"]["install_id"].as_str().unwrap();
            serde_json::to_value(api.status(id).unwrap()).unwrap()
        }
    };

    // The loader cannot be loaded, and then a file of the mod.
    for project in ["works", "missing"] {
        let accepted = journey
            .api
            .post("/api/v1/content/install", add(project))
            .await;
        let status = settled(&journey, accepted).await;
        assert_eq!(status["outcome"], "failed", "{project}: {status}");
        let is_installed = journey.is_installed(&loader).await;
        assert_eq!(is_installed, project == "missing");
        let now = registry.get_live(&id.parse().unwrap()).unwrap().instance;
        assert_eq!(now, before);
        assert!(!game.join("mods/fixture-mod.jar").exists());
        let broken = &journey.provider.state.fabric_artifact_failure;
        broken.store(false, std::sync::atomic::Ordering::SeqCst);
    }

    let accepted = journey
        .api
        .post("/api/v1/content/install", add("works"))
        .await;
    let status = settled(&journey, accepted).await;
    assert_eq!(status["outcome"], "succeeded", "{status}");
    let now = registry.get_live(&id.parse().unwrap()).unwrap().instance;
    assert_eq!(
        (now.version_id.as_str(), now.loader_key.as_str()),
        (&*loader, "fabric")
    );
    let same_game = axial_app::instances::model::Instance {
        version_id: before.version_id.clone(),
        loader_key: before.loader_key.clone(),
        revision: before.revision,
        ..now
    };
    assert_eq!(same_game, before);
    assert_eq!(
        std::fs::read(game.join("mods/fixture-mod.jar")).unwrap(),
        fixture_mod()
    );
    assert_eq!(std::fs::read(game.join("options.txt")).unwrap(), b"fov:0.5");
    assert_eq!(
        std::fs::read(game.join("saves/World/level.dat")).unwrap(),
        CANARY
    );
    let shown = row(&journey.api, &id, "launch").await;
    assert_eq!(shown["version_display"]["supports_mods"], true);
    journey.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_corrupted_client_is_never_installed() {
    let journey = Journey::start(Provider::start_with_corrupt_client().await).await;
    let accepted = journey
        .api
        .post(
            "/api/v1/install/queue",
            json!({"kind":"vanilla","version_id":VERSION}),
        )
        .await;
    let terminal = finished_install(&journey.api, &accepted).await;
    assert_eq!(terminal["outcome"], "failed", "{terminal}");
    assert!(!journey.is_installed(VERSION).await);
    let journey = journey.reopen().await;
    assert!(!journey.is_installed(VERSION).await);
    journey.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn create_uses_what_was_downloaded_while_the_player_chose() {
    let journey = Journey::start(Provider::start().await).await;
    let api = &journey.api;
    journey.provider.seed_catalog(&journey.library());
    let prepared = api.post("/api/v1/install/prepare", json!(VERSION)).await;
    assert!(prepared.is_null());
    assert!(!journey.library().join("versions").exists());
    api.post(
        "/api/v1/instances",
        json!({"name":"Progressive","selection_id":format!("vanilla|{VERSION}")}),
    )
    .await;
    api.events()
        .await
        .until("installs", |installs| installs["active"].is_null())
        .await;
    assert!(journey.is_installed(VERSION).await);
    let requests = journey.requests();
    let files = journey.provider.state.routes.keys().filter(|path| {
        path.starts_with("GET /assets/objects/")
            || path.ends_with(".jar")
            || path.ends_with("/java")
            || path.ends_with("/fake_java.py")
    });
    for path in files {
        let loaded = requests.iter().filter(|seen| *seen == path).count();
        assert_eq!(loaded, 1, "{path}");
    }
    // Nothing goes on with the downloads now, so they do not stay.
    let parts = journey.library().join("downloads");
    tokio::time::timeout(Duration::from_secs(8), async {
        while parts.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    journey.close().await;
}

const LEFT_GAME_EXIT: i32 = 75;

/// Axial can end without a word while a game runs. The next one goes on with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_running_game_is_taken_back_by_the_next_axial() {
    let journey = Journey::start(Provider::start().await).await;
    journey.install().await;
    let instance = journey.create(json!({"name":"Left running"})).await;
    let library = journey.library();
    let Journey {
        services,
        provider,
        temporary,
        _alone,
        ..
    } = journey;
    close(services).await;
    provider.shutdown().await;
    let profile = temporary.path().join("profile");

    // The game ends with this listener, however the test ends.
    let leash = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut output = tempfile::tempfile_in(temporary.path()).unwrap();
    let child = tokio::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "offline_journey_tests::an_axial_that_leaves_its_game_running",
            "--ignored",
            "--nocapture",
        ])
        .env(LEFT_GAME_PROFILE, &profile)
        .env(LEFT_GAME_INSTANCE, &instance)
        .env(GAME_LEASH, leash.local_addr().unwrap().port().to_string())
        .stdout(std::process::Stdio::from(output.try_clone().unwrap()))
        .stderr(std::process::Stdio::from(output.try_clone().unwrap()))
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    assert_fixture_child_exit(child, &mut output, LEFT_GAME_EXIT).await;
    let left: Value =
        serde_json::from_slice(&std::fs::read(profile.with_extension("left")).unwrap()).unwrap();

    let services = open(&profile).await;
    let api = Api::new(&services);
    let taken_back = &api.state("sessions").await[0];
    for field in [
        "session_id",
        "instance_id",
        "pid",
        "launched_at",
        "started_at_ms",
        "phase",
    ] {
        assert_eq!(taken_back[field], left[field], "{field}");
    }
    let refused = api
        .response(
            reqwest::Method::POST,
            "/api/v1/launch",
            Some(json!({"instance_id":instance})),
        )
        .await;
    assert_eq!(refused.0, StatusCode::CONFLICT);
    assert_eq!(refused.1["code"], "instance_busy");
    // The log is whole, and Stop reaches the process that the game started.
    let session = left["session_id"].as_str().unwrap();
    let processes = running_game(&api, session).await;
    stop_game(&api, session, &processes).await;
    let reports = api.get("/api/v1/launch/reports").await;
    assert_eq!(reports["reports"][0]["session_id"], session);
    row(&api, &instance, "launch").await;
    close(services).await;

    let services = open(&profile).await;
    let api = Api::new(&services);
    assert_eq!(api.state("sessions").await, json!([]));
    for folder in ["cache/natives", "output"] {
        let left = std::fs::read_dir(library.join(folder)).unwrap();
        assert_eq!(left.count(), 0, "{folder}");
    }
    close(services).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "subprocess helper that exits while its game still runs"]
async fn an_axial_that_leaves_its_game_running() {
    let profile = PathBuf::from(std::env::var_os(LEFT_GAME_PROFILE).unwrap());
    assert_eq!(std::fs::canonicalize(&profile).unwrap(), profile);
    let instance = std::env::var(LEFT_GAME_INSTANCE).unwrap();
    let services = open(&profile).await;
    let api = Api::new(&services);
    let session = play(&api, &instance).await;
    running_game(&api, &session).await;
    let left = game(&api.state("sessions").await, &session).to_string();
    std::fs::write(profile.with_extension("left"), left).unwrap();
    std::process::exit(LEFT_GAME_EXIT);
}

async fn assert_fixture_child_exit(
    mut child: tokio::process::Child,
    output: &mut std::fs::File,
    expected: i32,
) {
    use std::io::{Read, Seek};

    let ended = tokio::time::timeout(Duration::from_secs(60), child.wait()).await;
    if ended.is_err() {
        let _ = child.kill().await;
    }
    let mut said = Vec::new();
    output.rewind().unwrap();
    output.read_to_end(&mut said).unwrap();
    let said = String::from_utf8_lossy(&said);
    assert_eq!(ended.unwrap().unwrap().code(), Some(expected), "{said}");
}
