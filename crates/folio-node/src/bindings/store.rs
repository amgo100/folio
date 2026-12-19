//! A project kept in the host's own store (SPEC §12.4, #1386), as
//! JavaScript calls: `Project.open(store)`, `load`, `update` and `save` on
//! a `Project`, saving and autosave on an `Editor`, and `MemoryStore`, a
//! store in memory that also takes snapshots.
//!
//! A store is any object with four functions, which the addon calls
//! synchronously, during the call that was given it:
//!
//! ```text
//! paths(): string[]                       every file's project path
//! read(path): Uint8Array | string | null  a file's bytes, or null
//! write(path, bytes: Buffer): void        writes a file, adding it if new
//! remove(path): boolean                   whether there was one
//! ```
//!
//! so a host's own database is the store and the project has no other
//! copy. A host whose storage answers asynchronously reads it into a
//! `MemoryStore` first. The functions must not call the `Project` or
//! `Editor` they serve: the call that is waiting on them holds it. A
//! function that throws fails the call with that error.

use std::io;
use std::time::Duration;

use napi::bindgen_prelude::{
    Buffer, Either, FnArgs, Function, JsObjectValue, Null, Object, Result, Uint8Array, Unknown,
};
use napi_derive::napi;

use super::edit::JsEditor;
use super::{JsProject, js, json};
use folio::store::{MemoryStore, SourceStore};

/// A file of a store: its project path and its bytes.
#[napi(object, js_name = "StoredFile")]
pub struct JsStoredFile {
    /// Its path in the project, as `chapters/one.fol`.
    pub path: String,
    /// Its bytes.
    pub bytes: Buffer,
}

/// What a store's `read` answers.
type Read = Option<Either<Uint8Array, String>>;

/// A store the host implements in JavaScript.
pub(super) struct JsStore<'a, 'env> {
    pub(super) object: &'a Object<'env>,
}

fn io(error: napi::Error) -> io::Error {
    io::Error::other(error.reason.clone())
}

impl JsStore<'_, '_> {
    /// Calls the store's function `name` with the store as `this`, so that
    /// methods of a class see their object.
    fn call<Args, Return>(&self, name: &str, args: Args) -> io::Result<Return>
    where
        Args: napi::bindgen_prelude::JsValuesTupleIntoVec,
        Return: napi::bindgen_prelude::FromNapiValue,
    {
        let f: Function<'_, Args, Return> = self
            .object
            .get_named_property(name)
            .map_err(|_| io::Error::other(format!("the store has no function `{name}`")))?;
        f.bind(self.object).map_err(io)?.call(args).map_err(io)
    }
}

impl SourceStore for JsStore<'_, '_> {
    fn paths(&mut self) -> io::Result<Vec<String>> {
        self.call("paths", ())
    }

    fn read(&self, path: &str) -> io::Result<Option<Vec<u8>>> {
        let read: Read = self.call("read", path.to_owned())?;
        Ok(read.map(|bytes| match bytes {
            Either::A(bytes) => bytes.to_vec(),
            Either::B(text) => text.into_bytes(),
        }))
    }

    fn write(&mut self, path: &str, bytes: &[u8]) -> io::Result<()> {
        let args: FnArgs<(String, Buffer)> = (path.to_owned(), Buffer::from(bytes.to_vec())).into();
        let _: Unknown<'_> = self.call("write", args)?;
        Ok(())
    }

    fn remove(&mut self, path: &str) -> io::Result<bool> {
        let removed: Option<Either<bool, Null>> = self.call("remove", path.to_owned())?;
        Ok(matches!(removed, Some(Either::A(true))))
    }
}

fn paths(paths: &[String]) -> Vec<&str> {
    paths.iter().map(String::as_str).collect()
}

#[napi]
impl JsProject {
    /// A project read from a store: its `folio.toml`, `folio.lock` and
    /// every other file, sorted as a folder's would be (hidden files and
    /// the outputs of its builds are not read). Packages declared by a path
    /// outside the project are in the store under their roots in the
    /// project (`@school/house/lib.fol`).
    #[napi(factory)]
    pub fn open(store: Object<'_>) -> Result<Self> {
        let mut store = JsStore { object: &store };
        crate::store::open(&mut store)
            .map(|host| Self { host })
            .map_err(js)
    }

    /// Reads every file of the store again, removing those it no longer
    /// has (the files of packages the host serves stay); the paths that
    /// changed.
    #[napi]
    pub fn load(&mut self, store: Object<'_>) -> Result<Vec<String>> {
        let mut store = JsStore { object: &store };
        crate::store::load(&mut self.host, &mut store).map_err(js)
    }

    /// Brings the project in step with the store at the paths that changed
    /// in it, a directory standing for every file under it and `""` for
    /// every file. Answers `{ changed, errors }`: the paths whose contents
    /// changed, and the errors of a `folio.toml` or `folio.lock` the
    /// project did not take, or `null`.
    #[napi]
    pub fn update(&mut self, store: Object<'_>, changed: Vec<String>) -> Result<serde_json::Value> {
        let mut store = JsStore { object: &store };
        json(&crate::store::update(&mut self.host, &mut store, &paths(&changed)).map_err(js)?)
    }

    /// Writes a file through the store and brings the project in step.
    /// Answers `{ changed, errors }` as `update` does: no paths for a save
    /// that changes nothing.
    #[napi]
    pub fn save(
        &mut self,
        store: Object<'_>,
        path: String,
        bytes: Buffer,
    ) -> Result<serde_json::Value> {
        let mut store = JsStore { object: &store };
        json(&crate::store::save(&mut self.host, &mut store, &path, &bytes).map_err(js)?)
    }
}

#[napi]
impl JsEditor {
    /// Saves a buffer through the store and marks it saved (SPEC §12.4);
    /// answers its state.
    #[napi]
    pub fn save(
        &mut self,
        project: &mut JsProject,
        store: Object<'_>,
        path: String,
    ) -> Result<serde_json::Value> {
        let mut store = JsStore { object: &store };
        json(
            &self
                .editing
                .save(&mut project.host, &mut store, &path)
                .map_err(js)?,
        )
    }

    /// Saves every modified buffer through the store when the editor has
    /// been idle for `idleMs` milliseconds by the host's clock, at least
    /// one second. Answers `{ saved, failed }`: the paths saved, and each
    /// buffer that could not be saved as `{ path, message }`. One that
    /// fails does not stop the others, and stays modified.
    #[napi]
    pub fn autosave(
        &mut self,
        project: &mut JsProject,
        store: Object<'_>,
        idle_ms: f64,
    ) -> Result<serde_json::Value> {
        // A negative or unknown time is no idle time; one past what a
        // duration holds is the longest.
        let idle = if idle_ms > 0.0 {
            Duration::try_from_secs_f64(idle_ms / 1000.0).unwrap_or(Duration::MAX)
        } else {
            Duration::ZERO
        };
        let mut store = JsStore { object: &store };
        json(&self.editing.autosave(&mut project.host, &mut store, idle))
    }

    /// Takes in paths that changed in the store outside the editor: the
    /// project is brought in step, and each open buffer at or under them
    /// is `unchanged` (its own write), `reloaded`, in `conflict` (it keeps
    /// its unsaved text) or `removed`. Answers `{ changed, buffers, errors
    /// }`, `errors` those of a `folio.toml` or `folio.lock` the project did
    /// not take, or `null`.
    #[napi]
    pub fn store_changed(
        &mut self,
        project: &mut JsProject,
        store: Object<'_>,
        changed: Vec<String>,
    ) -> Result<serde_json::Value> {
        let mut store = JsStore { object: &store };
        json(
            &self
                .editing
                .store_changed(&mut project.host, &mut store, &paths(&changed))
                .map_err(js)?,
        )
    }
}

/// A store in memory (`folio::store::MemoryStore`), which a `Project`
/// opens and saves through as any store, and which takes a snapshot of
/// another store.
#[napi(js_name = "MemoryStore")]
pub struct JsMemoryStore {
    store: MemoryStore,
}

#[napi]
impl JsMemoryStore {
    /// A store of the given files, or an empty one.
    #[napi(constructor)]
    pub fn new(files: Option<Vec<JsStoredFile>>) -> Self {
        Self {
            store: MemoryStore::from_files(
                files
                    .unwrap_or_default()
                    .into_iter()
                    .map(|f| (f.path, f.bytes.to_vec())),
            ),
        }
    }

    /// A copy of every file another store holds: a snapshot of the
    /// project, its sources, lockfile and the compiler version its
    /// manifest pins, which `Project.open` opens later.
    #[napi(factory)]
    pub fn snapshot(store: Object<'_>) -> Result<Self> {
        let mut store = JsStore { object: &store };
        MemoryStore::snapshot(&mut store)
            .map(|store| Self { store })
            .map_err(|e| napi::Error::from_reason(e.to_string()))
    }

    /// Every file, in path order.
    #[napi]
    pub fn files(&self) -> Vec<JsStoredFile> {
        self.store
            .files()
            .iter()
            .map(|(path, bytes)| JsStoredFile {
                path: path.clone(),
                bytes: Buffer::from(bytes.clone()),
            })
            .collect()
    }

    /// The paths of every file.
    #[napi]
    pub fn paths(&mut self) -> Vec<String> {
        self.store.files().keys().cloned().collect()
    }

    /// A file's bytes, or `null`.
    #[napi]
    pub fn read(&self, path: String) -> Option<Buffer> {
        self.store.files().get(&path).cloned().map(Buffer::from)
    }

    /// Writes a file, adding it if it is new.
    #[napi]
    pub fn write(&mut self, path: String, bytes: Buffer) {
        self.store.insert(path, bytes.to_vec());
    }

    /// Removes a file; whether there was one.
    #[napi]
    pub fn remove(&mut self, path: String) -> bool {
        self.store.remove(&path).unwrap_or(false)
    }
}
