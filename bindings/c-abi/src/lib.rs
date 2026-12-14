//! Stable C ABI for the Windows candidate and future native bridges.
#![deny(unsafe_op_in_unsafe_fn)]
#![allow(clippy::missing_safety_doc)] // Raw pointer requirements are in the public C header.

#[cfg(panic = "abort")]
compile_error!("The C ABI requires panic unwinding for containment");

mod status;
mod tasks;

use privatedocs_core::{
    Alpha, EditHistory, JobLimits, MAX_EDGE, MAX_ICC_INPUT_BYTES, MAX_INPUT_BYTES, MAX_JOB_ITEMS,
    MAX_PDF_BYTES, MAX_PDF_PLAN_BYTES, MAX_PIXELS, MAX_PLAN_BYTES, MAX_RGBA_INPUT_BYTES,
    MAX_WORKING_BYTES, PDF_PLAN_VERSION, PdfPlan, RgbaInput, SINGLE_IMAGE_VERSION, Session,
    SingleImagePlan, Size,
};
use status::{
    BAD_STATE, BUSY, INVALID_ARGUMENT, INVALID_HANDLE, OK, RESOURCE_LIMIT, Reply, Status,
};
use std::{
    collections::HashMap,
    ffi::c_void,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, LazyLock, Mutex, MutexGuard, TryLockError},
};
use tasks::{Entry, Io, Load, Mode, Publish, Task};

const MAX_SESSIONS: usize = 4;
const MAX_JOBS: usize = 4;
static ENGINE: Mutex<()> = Mutex::new(());
static REGISTRY: LazyLock<Mutex<Registry>> = LazyLock::new(|| Mutex::new(Registry::default()));

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Handle {
    pub id: u64,
    pub code: Status,
    pub reserved: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Capabilities {
    pub flags: u32,
    pub max_edge: u32,
    pub max_pixels: u64,
    pub max_input_bytes: u64,
    pub max_raw_bytes: u64,
    pub max_pdf_bytes: u64,
    pub max_working_bytes: u64,
    pub max_items: u32,
    pub max_sessions: u32,
    pub max_jobs: u32,
    pub single_plan_version: u32,
    pub pdf_plan_version: u32,
    pub max_icc_bytes: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Progress {
    pub code: Status,
    pub state: u32,
    pub phase: u32,
    pub completed: u32,
    pub total: u32,
    pub error: Status,
    pub batch_state: u32,
    pub reserved: u32,
    pub published_bytes: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct ResultInfo {
    pub bytes: u64,
    pub code: Status,
    pub format: u32,
    pub width: u32,
    pub height: u32,
    pub pages: u32,
    pub reserved: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Item {
    pub image: ResultInfo,
    pub code: Status,
    pub outcome: u32,
    pub error: Status,
    pub reserved: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Copied {
    pub bytes: u64,
    pub code: Status,
    pub reserved: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Limits {
    pub max_working_bytes: u64,
    pub max_output_bytes: u64,
    pub max_items: u32,
    pub reserved: u32,
}

impl Limits {
    fn resolve(self) -> Reply<JobLimits> {
        if self.reserved != 0 {
            return Err(INVALID_ARGUMENT);
        }
        let mut limits = JobLimits::default();
        if self.max_items != 0 {
            limits.max_items = self.max_items as usize;
        }
        if self.max_working_bytes != 0 {
            limits.max_working_bytes =
                usize::try_from(self.max_working_bytes).map_err(|_| RESOURCE_LIMIT)?;
        }
        if self.max_output_bytes != 0 {
            limits.max_output_bytes =
                usize::try_from(self.max_output_bytes).map_err(|_| RESOURCE_LIMIT)?;
        }
        Ok(limits)
    }
}

#[derive(Default)]
struct Registry {
    last: u64,
    sessions: HashMap<u64, Arc<ImageSession>>,
    jobs: HashMap<u64, Arc<Entry>>,
}

impl Registry {
    fn allocate(&mut self) -> Reply<u64> {
        self.last = self.last.checked_add(1).ok_or(RESOURCE_LIMIT)?;
        Ok(self.last)
    }
}

fn registry() -> MutexGuard<'static, Registry> {
    REGISTRY
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn engine() -> Reply<MutexGuard<'static, ()>> {
    match ENGINE.try_lock() {
        Ok(guard) => Ok(guard),
        Err(TryLockError::WouldBlock) => Err(BUSY),
        Err(TryLockError::Poisoned(error)) => Ok(error.into_inner()),
    }
}

fn guarded<T>(failure: impl FnOnce(Status) -> T, op: impl FnOnce() -> Reply<T>) -> T {
    match catch_unwind(AssertUnwindSafe(op)) {
        Ok(Ok(value)) => value,
        Ok(Err(code)) => failure(code),
        Err(_) => failure(status::PANIC),
    }
}

fn action(op: impl FnOnce() -> Reply<()>) -> Status {
    guarded(|status| status, || op().map(|()| OK))
}

fn session(open: impl FnOnce() -> privatedocs_core::Result<Session>) -> Reply<Handle> {
    let _engine = engine()?;
    if registry().sessions.len() >= MAX_SESSIONS {
        return Err(RESOURCE_LIMIT);
    }
    let value = open().map_err(status::code)?;
    let mut registry = registry();
    let id = registry.allocate()?;
    registry.sessions.insert(
        id,
        Arc::new(ImageSession {
            source: Arc::new(value),
            edits: Mutex::new(None),
        }),
    );
    Ok(Handle {
        id,
        ..Handle::default()
    })
}

fn job_handle(task: Task) -> Reply<Handle> {
    let mut registry = registry();
    if registry.jobs.len() >= MAX_JOBS {
        return Err(RESOURCE_LIMIT);
    }
    let id = registry.allocate()?;
    registry.jobs.insert(id, Arc::new(Entry::new(task)));
    Ok(Handle {
        id,
        ..Handle::default()
    })
}

fn job(id: u64) -> Reply<Arc<Entry>> {
    registry().jobs.get(&id).cloned().ok_or(INVALID_HANDLE)
}

fn handle_error(code: Status) -> Handle {
    Handle {
        code,
        ..Handle::default()
    }
}

unsafe fn bytes<'a>(data: *const u8, len: usize, limit: usize) -> Reply<&'a [u8]> {
    if len > limit {
        return Err(RESOURCE_LIMIT);
    }
    if len == 0 {
        return Ok(&[]);
    }
    if data.is_null() {
        return Err(INVALID_ARGUMENT);
    }
    // Foreign callers provide a readable range for the duration of the enclosing call.
    Ok(unsafe { std::slice::from_raw_parts(data, len) })
}

#[unsafe(no_mangle)]
pub extern "C" fn wnpd_abi_version() -> u32 {
    1 << 16
}

#[unsafe(no_mangle)]
pub extern "C" fn wnpd_core_version() -> u32 {
    1 << 8
}

#[unsafe(no_mangle)]
pub extern "C" fn wnpd_capabilities() -> Capabilities {
    Capabilities {
        flags: 0x3f,
        max_edge: MAX_EDGE,
        max_pixels: MAX_PIXELS,
        max_input_bytes: MAX_INPUT_BYTES as u64,
        max_raw_bytes: MAX_RGBA_INPUT_BYTES as u64,
        max_pdf_bytes: MAX_PDF_BYTES as u64,
        max_working_bytes: MAX_WORKING_BYTES as u64,
        max_items: MAX_JOB_ITEMS as u32,
        max_sessions: MAX_SESSIONS as u32,
        max_jobs: MAX_JOBS as u32,
        single_plan_version: SINGLE_IMAGE_VERSION.into(),
        pdf_plan_version: PDF_PLAN_VERSION.into(),
        max_icc_bytes: MAX_ICC_INPUT_BYTES as u32,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wnpd_session_open(data: *const u8, len: usize) -> Handle {
    guarded(handle_error, || {
        let source = unsafe { bytes(data, len, MAX_INPUT_BYTES) }?;
        session(|| Session::open(source))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wnpd_session_open_rgba(
    data: *const u8,
    len: usize,
    width: u32,
    height: u32,
    stride: usize,
    orientation: u32,
    alpha: u32,
    color: u32,
    icc: *const u8,
    icc_len: usize,
) -> Handle {
    guarded(handle_error, || {
        let pixels = unsafe { bytes(data, len, MAX_RGBA_INPUT_BYTES) }?;
        let alpha = match alpha {
            0 => Alpha::Straight,
            1 => Alpha::Premultiplied,
            _ => return Err(INVALID_ARGUMENT),
        };
        let profile = match (color, icc_len) {
            (0, 0) => None,
            (1, 1..) => Some(unsafe { bytes(icc, icc_len, MAX_ICC_INPUT_BYTES) }?),
            _ => return Err(INVALID_ARGUMENT),
        };
        let orientation = u8::try_from(orientation)
            .map_err(|_| status::code(privatedocs_core::Error::InvalidOrientation))?;
        session(|| {
            Session::open_rgba(RgbaInput {
                pixels,
                size: Size { width, height },
                row_stride: stride,
                orientation,
                alpha,
                icc: profile,
            })
        })
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn wnpd_session_info(id: u64) -> ResultInfo {
    guarded(
        |code| ResultInfo {
            code,
            ..ResultInfo::default()
        },
        || {
            let registry = registry();
            let size = registry
                .sessions
                .get(&id)
                .ok_or(INVALID_HANDLE)?
                .source
                .source_size();
            Ok(ResultInfo {
                width: size.width,
                height: size.height,
                ..ResultInfo::default()
            })
        },
    )
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wnpd_prepare_image(
    id: u64,
    mode: u32,
    edge: u32,
    json: *const u8,
    len: usize,
) -> Handle {
    guarded(handle_error, || {
        let mode = parse_mode(mode, edge)?;
        let session = image_session(id)?;
        let plan = SingleImagePlan::from_json(unsafe { bytes(json, len, MAX_PLAN_BYTES) }?)
            .map_err(status::code)?;
        let job = session.source.prepare_single(plan).map_err(status::code)?;
        job_handle(Task::Single {
            session: Arc::clone(&session.source),
            job,
            mode,
        })
    })
}

struct ImageSession {
    source: Arc<Session>,
    edits: Mutex<Option<EditHistory>>,
}

impl ImageSession {
    fn history(&self) -> MutexGuard<'_, Option<EditHistory>> {
        self.edits
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

fn image_session(id: u64) -> Reply<Arc<ImageSession>> {
    registry().sessions.get(&id).cloned().ok_or(INVALID_HANDLE)
}

fn parse_mode(mode: u32, edge: u32) -> Reply<Mode> {
    match (mode, edge) {
        (1, 0) => Ok(Mode::Export),
        (2, 1..=MAX_EDGE) => Ok(Mode::Preview(edge)),
        (3, 1..=MAX_EDGE) => Ok(Mode::Compare(edge)),
        _ => Err(INVALID_ARGUMENT),
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct EditState {
    pub code: Status,
    pub can_undo: u32,
    pub can_redo: u32,
    pub reserved: u32,
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wnpd_edit_set(
    id: u64,
    operation: u32,
    json: *const u8,
    len: usize,
) -> Status {
    action(|| {
        let session = image_session(id)?;
        let plan = SingleImagePlan::from_json(unsafe { bytes(json, len, MAX_PLAN_BYTES) }?)
            .map_err(status::code)?;
        let mut edits = session.history();
        match operation {
            1 => {
                *edits = Some(EditHistory::new(&session.source, plan).map_err(status::code)?);
                Ok(())
            }
            2 => edits
                .as_mut()
                .ok_or(BAD_STATE)?
                .apply(&session.source, plan)
                .map_err(status::code),
            _ => Err(INVALID_ARGUMENT),
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn wnpd_edit_step(id: u64, direction: u32) -> Status {
    action(|| {
        let session = image_session(id)?;
        let mut edits = session.history();
        let edit = edits.as_mut().ok_or(BAD_STATE)?;
        let moved = match direction {
            1 => edit.undo(),
            2 => edit.redo(),
            _ => return Err(INVALID_ARGUMENT),
        };
        if moved {
            Ok(())
        } else {
            Err(status::NOT_FOUND)
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn wnpd_edit_state(id: u64) -> EditState {
    guarded(
        |code| EditState {
            code,
            ..EditState::default()
        },
        || {
            let session = image_session(id)?;
            let edits = session.history();
            let edit = edits.as_ref().ok_or(BAD_STATE)?;
            Ok(EditState {
                can_undo: edit.can_undo().into(),
                can_redo: edit.can_redo().into(),
                ..EditState::default()
            })
        },
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn wnpd_prepare_current(id: u64, mode: u32, edge: u32) -> Handle {
    guarded(handle_error, || {
        let mode = parse_mode(mode, edge)?;
        let session = image_session(id)?;
        let job = session
            .history()
            .as_ref()
            .ok_or(BAD_STATE)?
            .prepare(&session.source)
            .map_err(status::code)?;
        job_handle(Task::Single {
            session: Arc::clone(&session.source),
            job,
            mode,
        })
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wnpd_prepare_pdf(json: *const u8, len: usize, limits: Limits) -> Handle {
    guarded(handle_error, || {
        let data = unsafe { bytes(json, len, MAX_PDF_PLAN_BYTES) }?;
        let plan = PdfPlan::from_json(data).map_err(status::code)?;
        let limits = limits.resolve()?;
        plan.validate(limits).map_err(status::code)?;
        job_handle(Task::Pdf(plan, limits))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wnpd_prepare_batch(
    count: u32,
    json: *const u8,
    len: usize,
    limits: Limits,
) -> Handle {
    guarded(handle_error, || {
        let count = count as usize;
        let limits = limits.resolve()?;
        limits.check(count).map_err(status::code)?;
        let plan = SingleImagePlan::from_json(unsafe { bytes(json, len, MAX_PLAN_BYTES) }?)
            .map_err(status::code)?;
        plan.validate_parameters().map_err(status::code)?;
        job_handle(Task::Batch {
            count,
            plan,
            limits,
        })
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wnpd_job_run(
    id: u64,
    context: *mut c_void,
    load: Option<Load>,
    publish: Option<Publish>,
) -> Status {
    action(|| {
        let entry = job(id)?;
        if entry.poll().state != 1 {
            return Err(BAD_STATE);
        }
        let _engine = engine()?;
        entry.run(Io {
            context,
            load,
            publish,
        })
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn wnpd_job_cancel(id: u64) -> Status {
    action(|| job(id)?.cancel())
}

#[unsafe(no_mangle)]
pub extern "C" fn wnpd_job_poll(id: u64) -> Progress {
    guarded(
        |code| Progress {
            code,
            ..Progress::default()
        },
        || Ok(job(id)?.poll()),
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn wnpd_job_result(id: u64, slot: u32) -> ResultInfo {
    guarded(
        |code| ResultInfo {
            code,
            ..ResultInfo::default()
        },
        || job(id)?.select_bytes(slot, |_, info| Ok(info)),
    )
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wnpd_job_copy(
    id: u64,
    slot: u32,
    offset: u64,
    dest: *mut u8,
    capacity: usize,
) -> Copied {
    guarded(
        |code| Copied {
            code,
            ..Copied::default()
        },
        || {
            if dest.is_null() && capacity != 0 {
                return Err(INVALID_ARGUMENT);
            }
            job(id)?.select_bytes(slot, |source, _| {
                let offset = usize::try_from(offset).map_err(|_| INVALID_ARGUMENT)?;
                let remainder = source.get(offset..).ok_or(INVALID_ARGUMENT)?;
                let length = capacity.min(remainder.len());
                if length != 0 {
                    // The caller provides writable, non-overlapping storage for the returned bytes.
                    unsafe { std::ptr::copy_nonoverlapping(remainder.as_ptr(), dest, length) };
                }
                Ok(Copied {
                    bytes: length as u64,
                    ..Copied::default()
                })
            })
        },
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn wnpd_job_item(id: u64, index: u32) -> Item {
    guarded(
        |code| Item {
            code,
            ..Item::default()
        },
        || job(id)?.item(index as usize),
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn wnpd_release(id: u64) -> Status {
    action(|| {
        let mut registry = registry();
        if let Some(entry) = registry.jobs.get(&id) {
            entry.retire()?;
            registry.jobs.remove(&id);
            return Ok(());
        }
        if registry.sessions.remove(&id).is_some() {
            Ok(())
        } else {
            Err(INVALID_HANDLE)
        }
    })
}

#[cfg(test)]
mod tests;
