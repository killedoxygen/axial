//! Verify one immutable delivery. Play may reopen a pin but never runs the compiler.
use super::*;
use std::time::{Duration, Instant};

const MAX_REPORT: u64 = 64 << 10;

#[path = "enrollment.rs"]
pub(crate) mod enrollment;
use crate::launch::linking::java_path;
use axial_minecraft::VersionJson;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Request {
    java: u32,
    namespace: String,
    client: Input,
    patches: Vec<Input>,
    libraries: Vec<Input>,
    official: Option<Input>,
    mappings: Option<Input>,
}

/// Preparation inputs from the installation and the checksum-pinned compiler
/// distribution. No command line is deserialized from a saved receipt.
#[derive(Clone)]
#[cfg_attr(
    feature = "test-support",
    derive(Deserialize),
    serde(deny_unknown_fields)
)]
pub struct Build {
    backend: Backend,
    compiler: Input,
    signed: Input,
    request: Request,
    /// FML resolves additional archives from its library directory outside -cp.
    #[cfg_attr(feature = "test-support", serde(default))]
    loader_libraries: Vec<Input>,
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Evidence {
    revision: Option<String>,
    sha256: String,
    official: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Receipt {
    backend: Backend,
    version: String,
    signed: String,
    classpath_libraries: usize,
    artifact: String,
    manifest: Value,
    inputs: Vec<Evidence>,
    revision: Option<String>,
}

fn output(root: &Path, sha256: String, extension: &str) -> Input {
    Input {
        path: root.join("compiled").join(format!("{sha256}.{extension}")),
        sha256,
    }
}

fn witness(revision: &FileRevisionObservation) -> Option<String> {
    revision.witness().ok().map(hex::encode)
}

fn sha(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

impl Build {
    fn inputs(&self) -> Vec<Input> {
        let q = &self.request;
        let mut files = vec![self.compiler.clone(), self.signed.clone()];
        if q.client != self.signed {
            files.push(q.client.clone());
        }
        files.extend(
            q.libraries
                .iter()
                .chain(&self.loader_libraries)
                .chain(&q.patches)
                .chain(&q.official)
                .chain(&q.mappings)
                .cloned(),
        );
        files
    }

    fn run(&self, java: &Path, cancelled: &dyn Fn() -> bool) -> io::Result<Vec<u8>> {
        let mut request = self.request.clone();
        request.libraries.extend_from_slice(&self.loader_libraries);
        let files = [&mut request.client]
            .into_iter()
            .chain(&mut request.patches);
        let files = files
            .chain(&mut request.libraries)
            .chain(&mut request.official);
        for file in files.chain(&mut request.mappings) {
            file.path = java_path(&file.path)?.into();
        }
        let request = serde_json::to_vec(&request)?;
        if request.len() > 1 << 20 {
            return Err(refused());
        }
        let mut process = Command::new(java);
        for key in crate::launch::jvm::ENVIRONMENT {
            process.env_remove(key);
        }
        let mut child = process
            .args(["-Xmx1536m", "-jar"])
            .arg(java_path(&self.compiler.path)?)
            .args(["deliver", self.backend.key()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut input = child.stdin.take().expect("piped compiler input");
        let output = child.stdout.take().expect("piped compiler output");
        let mut report = child.stderr.take().expect("piped compiler report");
        let limit = MAX_JAR + MAX_RECORD + 41;
        let deadline = Instant::now() + Duration::from_secs(90);
        std::thread::scope(|scope| {
            let transfer = std::thread::Builder::new().spawn_scoped(scope, move || {
                input.write_all(&request)?;
                drop(input);
                let mut frame = Vec::new();
                output.take(limit).read_to_end(&mut frame)?;
                if frame.len() as u64 >= limit {
                    return Err(refused());
                }
                Ok(frame)
            });
            let reported = std::thread::Builder::new().spawn_scoped(scope, move || {
                let mut kept = Vec::new();
                (&mut report).take(MAX_REPORT).read_to_end(&mut kept)?;
                io::copy(&mut report, &mut io::sink())?;
                Ok::<_, io::Error>(kept)
            });
            while transfer.is_ok() && !cancelled() && Instant::now() < deadline {
                match child.try_wait() {
                    Ok(Some(status)) if status.success() => {
                        return transfer?.join().map_err(|_| refused())?;
                    }
                    Ok(None) => std::thread::sleep(Duration::from_millis(40)),
                    _ => break,
                }
            }
            let _ = child.kill();
            child.wait()?;
            if let Ok(Ok(Ok(report))) = reported.map(|thread| thread.join()) {
                let reason = crate::launch::tool::reason(&String::from_utf8_lossy(&report));
                tracing::debug!(backend = self.backend.key(), reason, "No delivery was made");
            }
            Err(refused())
        })
    }

    fn verify<'a>(&self, frame: &'a [u8]) -> io::Result<(Value, &'a [u8])> {
        let header = frame.get(..40).ok_or_else(refused)?;
        let n = u32::from_be_bytes(header[..4].try_into().unwrap()) as usize;
        let size = u32::from_be_bytes(header[4..8].try_into().unwrap()) as usize;
        if n > MAX_RECORD as usize || size > MAX_JAR as usize || frame.len() != 40 + n + size {
            return Err(refused());
        }
        let manifest: Value = serde_json::from_slice(&frame[40..40 + n])?;
        let jar = &frame[40 + n..];
        if !jar.starts_with(b"PK\x03\x04") || header[8..] != Sha256::digest(jar)[..] {
            return Err(refused());
        }
        self.verify_manifest(&manifest)?;
        Ok((manifest, jar))
    }

    fn verify_manifest(&self, manifest: &Value) -> io::Result<()> {
        let q = &self.request;
        let patches: Vec<_> = q.patches.iter().map(|f| &f.sha256).collect();
        let libraries: Vec<_> = q
            .libraries
            .iter()
            .chain(&self.loader_libraries)
            .map(|f| &f.sha256)
            .collect();
        let output = manifest["emitted"].as_object().ok_or_else(refused)?;
        if manifest["format"] != 2
            || manifest["javaTarget"] != q.java
            || manifest["namespace"] != q.namespace
            || manifest["compilerDigest"] != self.compiler.sha256
            || manifest["inputs"]
                != json!({
                    "client": q.client.sha256, "patches": patches,
                    "libraries": libraries, "official": q.official.as_ref().map(|f| &f.sha256),
                    "mappings": q.mappings.as_ref().map(|f| &f.sha256)
                })
            || output.is_empty()
            || output.len() > 256
        {
            return Err(refused());
        }
        let mut active = std::collections::BTreeSet::new();
        let mut owners = std::collections::BTreeMap::new();
        for plan in manifest["capabilities"].as_array().ok_or_else(refused)? {
            let id = plan["id"].as_str().ok_or_else(refused)?;
            let classes = plan["ownedClasses"].as_array().ok_or_else(refused)?;
            if plan["status"] != "resolved" || classes.is_empty() {
                continue;
            }
            if plan["requires"]
                .as_array()
                .ok_or_else(refused)?
                .iter()
                .any(|dep| dep.as_str().is_none_or(|key| !active.contains(key)))
                || id == "runtime"
                || !active.insert(id)
            {
                return Err(refused());
            }
            for class in classes {
                let name = class.as_str().ok_or_else(refused)?;
                if name.starts_with("axial/") || owners.insert(name, id).is_some() {
                    return Err(refused());
                }
            }
        }
        if owners.is_empty() {
            return Err(refused());
        }
        for (name, entry) in output {
            let owner = if name.starts_with("axial/runtime/") {
                "runtime"
            } else {
                owners.remove(name.as_str()).ok_or_else(refused)?
            };
            if entry["owner"] != owner
                || !matches!(entry["length"].as_u64(), Some(1..=8_388_608))
                || entry["sha256"]
                    .as_str()
                    .is_none_or(|s| s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()))
            {
                return Err(refused());
            }
        }
        if !owners.is_empty() {
            return Err(refused());
        }
        Ok(())
    }

    // A pin comes from the launcher. Files in the writable library never authorize themselves.
    fn receipt(
        &self,
        op: &ManagedLibraryOperation,
        root: &Path,
        base: &VersionJson,
        pin: [u8; 32],
    ) -> io::Result<(Receipt, FileRevisionObservation)> {
        let path = output(root, hex::encode(pin), "json").relative(root)?;
        let file = op.observe_file(&path)?.ok_or_else(refused)?;
        let bytes = file.read_bounded(MAX_RECORD)?;
        if Sha256::digest(&bytes)[..] != pin {
            return Err(refused());
        }
        let saved: Receipt = serde_json::from_slice(&bytes)?;
        if saved.backend != self.backend
            || saved.version != base.id
            || (!self.signed.sha256.is_empty() && saved.signed != self.signed.sha256)
            || saved.classpath_libraries != self.request.libraries.len()
            || saved.artifact.len() != 64
            || !saved.artifact.bytes().all(|c| c.is_ascii_hexdigit())
        {
            return Err(refused());
        }
        Ok((saved, file.revision_observation()))
    }

    fn verify_inputs(
        &self,
        op: &ManagedLibraryOperation,
        root: &Path,
        base: &VersionJson,
        known: &[Evidence],
    ) -> io::Result<(Revisions, Vec<Evidence>)> {
        let q = &self.request;
        let mut files = self.inputs();
        files.sort_by(|a, b| a.path.cmp(&b.path));
        let remaining = AtomicU64::new(1024_u64 << 20);
        let chunks = inspect(op, files.len(), |range| {
            let mut batch = op.file_batch();
            // Count even shared ancestors. Larger sets use the ordinary cursor.
            let mut handles = 640 * range.len() / files.len();
            let mut verified = Vec::with_capacity(range.len());
            for index in range {
                let input = &files[index];
                let path = input.relative(root)?;
                let (file, observed) = batch.observe_input(path, &mut handles)?;
                remaining
                    .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                        n.checked_sub(file.size())
                    })
                    .map_err(|_| refused())?;
                let entry = if input == &self.signed {
                    Some(base.downloads.client.as_ref().ok_or_else(refused)?)
                } else if q.official.as_ref() == Some(input) {
                    Some(
                        base.downloads
                            .client_mappings
                            .as_ref()
                            .ok_or_else(refused)?,
                    )
                } else {
                    None
                };
                let revision = file.revision_observation();
                let mut proof = Evidence {
                    revision: witness(&revision),
                    sha256: input.sha256.clone(),
                    official: entry.map(|e| e.sha1.clone()),
                };
                if entry.is_some_and(|e| e.size != file.size() as i64) {
                    return Err(refused());
                }
                let prior = known.get(index);
                if proof.revision.is_none() || prior != Some(&proof) {
                    if !known.is_empty() {
                        return Err(refused());
                    }
                    proof.sha256 = hex::encode(file.sha256_bounded(file.size())?);
                    if !input.sha256.is_empty() && proof.sha256 != input.sha256 {
                        return Err(refused());
                    }
                    if let Some(e) = entry
                        && hex::encode(file.sha1_bounded(file.size())?) != e.sha1
                    {
                        return Err(refused());
                    }
                }
                verified.push((observed, proof));
            }
            Ok(verified)
        })?;
        let (inputs, proofs): (Vec<_>, Vec<_>) = chunks.into_iter().flatten().unzip();
        Ok((inputs.into(), proofs))
    }

    // The launcher supplies all paths independently of the receipt. Only the
    // sorted digests come from the trusted pin, or from the cold inventory pass.
    fn bind(&self, proofs: &[Evidence]) -> io::Result<Self> {
        let mut build = self.clone();
        let q = &mut build.request;
        let signed = q.client == build.signed;
        let mut inputs = vec![&mut build.compiler, &mut build.signed];
        if !signed {
            inputs.push(&mut q.client);
        }
        inputs.extend(&mut q.libraries);
        inputs.extend(&mut build.loader_libraries);
        inputs.extend(&mut q.patches);
        inputs.extend(&mut q.official);
        inputs.extend(&mut q.mappings);
        inputs.sort_by(|a, b| a.path.cmp(&b.path));
        if inputs.len() != proofs.len() {
            return Err(refused());
        }
        for (file, proof) in inputs.into_iter().zip(proofs) {
            if !file.sha256.is_empty() && proof.sha256 != file.sha256 {
                return Err(refused());
            }
            file.sha256.clone_from(&proof.sha256);
        }
        if signed {
            q.client = build.signed.clone();
        }
        Ok(build)
    }

    pub fn prepare(
        &self,
        op: &ManagedLibraryOperation,
        root: &Path,
        java: &Path,
        base: &VersionJson,
        trusted: Option<[u8; 32]>,
    ) -> io::Result<Prepared> {
        self.prepare_until(op, root, java, base, trusted, &|| false)
    }

    fn prepare_until(
        &self,
        op: &ManagedLibraryOperation,
        root: &Path,
        java: &Path,
        base: &VersionJson,
        trusted: Option<[u8; 32]>,
        cancelled: &dyn Fn() -> bool,
    ) -> io::Result<Prepared> {
        op.validate_read_projection(root)?;
        let q = &self.request;
        let fml = matches!(self.backend, Backend::Forge | Backend::Neoforge);
        if q.libraries.len() + self.loader_libraries.len() + q.patches.len() > 512
            || q.libraries.is_empty()
            || (fml && self.loader_libraries.is_empty())
            || (!fml && !self.loader_libraries.is_empty())
            || q.java as i32 != base.java_for(&base.id).major_version
            || self.backend == Backend::Vanilla
                && (q.client != self.signed || !q.patches.is_empty())
        {
            return Err(refused());
        }
        let saved = trusted
            .map(|pin| {
                let (record, file) =
                    op.observe_validated(|| self.receipt(op, root, base, pin))??;
                Ok::<_, io::Error>((pin, record, file))
            })
            .transpose()?;
        let (pin, record_revision, artifact_revision, artifact, inputs) =
            if let Some((pin, saved, record)) = saved {
                let build = self.bind(&saved.inputs)?;
                if build.signed.sha256 != saved.signed {
                    return Err(refused());
                }
                build.verify_manifest(&saved.manifest)?;
                let artifact = output(root, saved.artifact, "jar");
                let path = artifact.relative(root)?;
                let file = op
                    .observe_validated(|| op.observe_file(&path))??
                    .ok_or_else(refused)?;
                let revision = file.revision_observation();
                if file.size() > MAX_JAR {
                    return Err(refused());
                }
                if saved.revision.is_none() || witness(&revision) != saved.revision {
                    return Err(refused());
                }
                // Finish reuse with the same guarded opens as cold verification.
                // Only a compiler run and publication need further input passes.
                let (inputs, _) = build.verify_inputs(op, root, base, &saved.inputs)?;
                (pin, record, revision, artifact, inputs)
            } else {
                let (inputs, proofs) = self.verify_inputs(op, root, base, &[])?;
                let build = self.bind(&proofs)?;
                if cancelled() {
                    return Err(refused());
                }
                let frame = build.run(java, cancelled)?;
                let (manifest, jar) = build.verify(&frame)?;
                if cancelled() {
                    return Err(refused());
                }
                let artifact = output(root, sha(jar), "jar");
                unchanged(op, &inputs)?;
                let (pin, record, revision) = op.publish_compiled(jar, |revision| {
                    Ok(serde_json::to_vec(&Receipt {
                        version: base.id.clone(),
                        backend: self.backend,
                        signed: build.signed.sha256.clone(),
                        classpath_libraries: q.libraries.len(),
                        artifact: artifact.sha256.clone(),
                        manifest,
                        inputs: proofs,
                        revision: witness(revision),
                    })?)
                })?;
                unchanged(op, &inputs)?;
                (pin, record, revision, artifact, inputs)
            };
        let record = output(root, hex::encode(pin), "json");
        let used = self.inputs();
        let published = used
            .iter()
            .chain([&record, &artifact])
            .filter_map(|file| file.path.strip_prefix(root.join("compiled")).ok()?.to_str())
            .map(str::to_owned)
            .collect();
        let classpath = q
            .libraries
            .iter()
            .chain([&self.signed])
            .map(|f| java_path_argument(&f.path).map_err(|_| refused()))
            .collect::<io::Result<_>>()?;
        Ok(Prepared {
            mods: None,
            backend: self.backend,
            classpath,
            inputs,
            record,
            record_revision,
            artifact,
            artifact_revision,
            published,
        })
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
