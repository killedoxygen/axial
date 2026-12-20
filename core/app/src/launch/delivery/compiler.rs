//! Blocking preparation, kept out of the automatic Play path until qualification.
use super::*;
use axial_minecraft::VersionJson;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::process::{Command, Stdio};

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
/// distribution. Only the isolated qualification driver can construct these.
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

    fn run(&self, java: &Path) -> io::Result<Vec<u8>> {
        let mut request = self.request.clone();
        request.libraries.extend_from_slice(&self.loader_libraries);
        let request = serde_json::to_vec(&request)?;
        if request.len() > 1 << 20 {
            return Err(refused());
        }
        let mut process = Command::new(java);
        for key in [
            "JAVA_TOOL_OPTIONS",
            "_JAVA_OPTIONS",
            "JDK_JAVA_OPTIONS",
            "CLASSPATH",
        ] {
            process.env_remove(key);
        }
        let mut child = process
            .args(["-Xmx1536m", "-jar"])
            .arg(&self.compiler.path)
            .args(["deliver", self.backend.key()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut frame = Vec::new();
        let limit = MAX_JAR + MAX_RECORD + 41;
        let result = (|| {
            child
                .stdin
                .take()
                .ok_or_else(refused)?
                .write_all(&request)?;
            child
                .stdout
                .take()
                .ok_or_else(refused)?
                .take(limit)
                .read_to_end(&mut frame)?;
            if frame.len() as u64 >= limit {
                return Err(refused());
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = child.kill();
        }
        let status = child.wait()?;
        result?;
        if !status.success() {
            return Err(refused());
        }
        Ok(frame)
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

    fn outputs(
        &self,
        op: &ManagedLibraryOperation,
        root: &Path,
        java: &Path,
        version: &str,
        inputs: &Revisions,
        trusted: Option<[u8; 32]>,
    ) -> io::Result<(Input, Input, bool)> {
        let cache = |manifest: &Value| {
            manifest["emitted"].as_object().is_some_and(|classes| {
                classes
                    .values()
                    .any(|entry| entry["owner"] == "preparation_cache")
            })
        };
        let output = |sha256: String, extension: &str| Input {
            path: root.join("compiled").join(format!("{sha256}.{extension}")),
            sha256,
        };
        // A filename in writable storage never supplies its own authority. Only
        // an independently retained receipt digest permits skipping compilation.
        if let Some(pin) = trusted {
            let record = output(hex::encode(pin), "json");
            if let Ok(file) = record.open(op, root, MAX_RECORD) {
                let saved: Value = serde_json::from_slice(&file.read_bounded(MAX_RECORD)?)?;
                if saved["backend"] == self.backend.key()
                    && saved["version"] == version
                    && saved["signed"] == self.signed.sha256
                    && saved["classpathLibraries"] == self.request.libraries.len()
                    && self.verify_manifest(&saved["manifest"]).is_ok()
                {
                    let sha = saved["artifact"].as_str().ok_or_else(refused)?;
                    let hash: [u8; 32] = hex::decode(sha)
                        .map_err(|_| refused())?
                        .try_into()
                        .map_err(|_| refused())?;
                    let jar = output(hex::encode(hash), "jar");
                    if jar.open(op, root, MAX_JAR).is_ok() {
                        return Ok((record, jar, cache(&saved["manifest"])));
                    }
                }
            }
        }
        let frame = self.run(java)?;
        let (manifest, jar) = self.verify(&frame)?;
        let artifact = output(sha(jar), "jar");
        let record = serde_json::to_vec(&json!({
            "version": version, "backend": self.backend, "signed": self.signed.sha256,
            "classpathLibraries": self.request.libraries.len(), "artifact": artifact.sha256, "manifest": manifest,
        }))?;
        unchanged(op, inputs)?;
        op.publish_compiled(jar, &record)?;
        Ok((output(sha(&record), "json"), artifact, cache(&manifest)))
    }

    pub fn prepare(
        &self,
        op: &ManagedLibraryOperation,
        root: &Path,
        java: &Path,
        base: &VersionJson,
        trusted: Option<[u8; 32]>,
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
        let inputs = self.inputs();
        let mut revisions = Vec::with_capacity(inputs.len());
        let mut budget = 1024_u64 << 20;
        for input in &inputs {
            let file = input.open(op, root, budget)?;
            budget -= file.size();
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
            if let Some(expected) = entry {
                if expected.size != file.size() as i64
                    || hex::encode(file.sha1_bounded(file.size())?) != expected.sha1
                {
                    return Err(refused());
                }
            }
            revisions.push((input.relative(root)?, file.revision_observation()));
        }
        let inputs = revisions.into();
        let (record, artifact, cache) = self.outputs(op, root, java, &base.id, &inputs, trusted)?;
        unchanged(op, &inputs)?;
        let classpath = q
            .libraries
            .iter()
            .chain([&self.signed])
            .map(|f| java_path_argument(&f.path).map_err(|_| refused()))
            .collect::<io::Result<_>>()?;
        Ok(Prepared {
            version: base.id.clone(),
            backend: self.backend,
            java: q.java,
            classpath,
            inputs,
            cache,
            record,
            artifact,
        })
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
