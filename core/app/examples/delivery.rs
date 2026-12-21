//! Offline acceptance driver for a disposable, managed test library.
//! The parent supplies fixture JVM arguments and owns the game process group.
use axial_app::launch::delivery::{self, Build};
use axial_minecraft::{VersionJson, managed_path::ManagedLibraryTestAuthority};
use serde::Deserialize;
use std::{io, path::PathBuf, process::Command};

#[derive(Deserialize)]
struct Fixture {
    root: PathBuf,
    java: PathBuf,
    base: VersionJson,
    loader: String,
    build: Build,
    receipt: Option<[u8; 32]>,
}

fn main() -> io::Result<()> {
    let mut args = std::env::args().skip(1);
    let config = args.next().expect("fixture");
    let fixture: Fixture =
        serde_json::from_reader(io::BufReader::new(std::fs::File::open(config)?))?;
    let mode = args.next().expect("mode");
    let stock: Vec<_> = args.collect();
    let op = ManagedLibraryTestAuthority::open(&fixture.root)?;
    let base = &fixture.base;
    let verification = std::time::Instant::now();
    let prepared = (mode != "off")
        .then(|| {
            fixture
                .build
                .prepare(&op, &fixture.root, &fixture.java, base, fixture.receipt)
        })
        .transpose()?;
    if let Some(prepared) = &prepared {
        eprintln!("receipt={}", prepared.receipt());
    }
    let candidate = prepared.as_ref().and_then(|prepared| {
        prepared
            .matches(
                mode != "off",
                &fixture.loader,
                &base.id,
                base.java_version.major_version as u32,
            )
            .then(|| prepared.admit(&op, &fixture.root, &stock))
            .flatten()
    });
    let delivery::Execution {
        backend: selected,
        program,
        args,
    } = delivery::select(candidate.as_ref(), &stock);
    assert!(program.is_none());
    eprintln!("delivery={selected}");
    if selected
        != if mode == "off" {
            "original"
        } else {
            &fixture.loader
        }
    {
        return Err(io::Error::other("unexpected selection"));
    }
    if mode == "check" {
        eprintln!("verification_us={}", verification.elapsed().as_micros());
        return Ok(());
    }
    if mode == "off" {
        assert_eq!(args.as_ref(), stock.as_slice());
    }
    let mut args = args.into_owned();
    let cp = args.iter().position(|v| v == "-cp").unwrap() + 1;
    args[cp].push(if cfg!(windows) { ';' } else { ':' });
    args[cp].push_str(&std::env::var("TEST_DRIVER").expect("observer path"));
    let mut game = Command::new(fixture.java);
    game.args(args);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(game.exec())
    }
    #[cfg(not(unix))]
    {
        if game.status()?.success() {
            Ok(())
        } else {
            Err(io::Error::other("game failed"))
        }
    }
}
