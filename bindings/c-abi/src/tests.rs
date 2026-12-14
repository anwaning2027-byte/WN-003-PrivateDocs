use super::*;
use std::ptr::{null, null_mut};

const SOURCE: &[u8] = include_bytes!("../../../shared/test-vectors/k2-source.png");
const SOURCE_PLAN: &[u8] = include_bytes!("../../../shared/test-vectors/k3-plan.json");
const P3: &[u8] = include_bytes!("../../../shared/test-vectors/DisplayP3-v2-micro.icc");
const P3_PNG: &[u8] = include_bytes!("../../../shared/test-vectors/p3.png");
const DEFAULT: &[u8] = br#"{"version":2}"#;
const PDF_PLAN: &[u8] = include_bytes!("../../../shared/test-vectors/k5a-pdf-plan.json");
const LIMITS: Limits = Limits {
    max_working_bytes: 0,
    max_output_bytes: 0,
    max_items: 0,
    reserved: 0,
};
static SERIAL: Mutex<()> = Mutex::new(());

fn open(data: &[u8]) -> Handle {
    unsafe { wnpd_session_open(data.as_ptr(), data.len()) }
}

fn image(session: u64, mode: u32, edge: u32, plan: &[u8]) -> Handle {
    unsafe { wnpd_prepare_image(session, mode, edge, plan.as_ptr(), plan.len()) }
}

fn take(data: Handle) -> u64 {
    assert_eq!(data.code, OK);
    assert_ne!(data.id, 0);
    data.id
}

fn run(id: u64) -> Status {
    unsafe { wnpd_job_run(id, null_mut(), None, None) }
}

fn copy_result(id: u64, slot: u32) -> Vec<u8> {
    let info = wnpd_job_result(id, slot);
    assert_eq!(info.code, OK);
    let mut output = vec![0; info.bytes as usize];
    let mut offset = 0;
    for chunk in output.chunks_mut(8096) {
        let result = unsafe { wnpd_job_copy(id, slot, offset, chunk.as_mut_ptr(), chunk.len()) };
        assert_eq!(result.code, OK);
        assert_eq!(result.bytes, chunk.len() as u64);
        offset += result.bytes;
    }
    assert_eq!(
        unsafe { wnpd_job_copy(id, slot, offset, null_mut(), 0) }.code,
        OK
    );
    assert_eq!(
        unsafe { wnpd_job_copy(id, slot, offset + 1, null_mut(), 0) }.code,
        INVALID_ARGUMENT
    );
    output
}

#[test]
fn comparison_snapshot_export_and_explicit_release() {
    let _serial = SERIAL.lock().unwrap();
    let session = take(open(SOURCE));
    let before = wnpd_session_info(session);
    assert!(before.width >= 192 && before.height >= 256);
    let id = take(image(session, 3, 128, SOURCE_PLAN));
    assert_eq!(wnpd_job_poll(id).state, 1);
    assert_eq!(wnpd_job_result(id, 0).code, status::NOT_READY);
    assert_eq!(wnpd_release(session), OK);
    assert_eq!(image(session, 1, 0, SOURCE_PLAN).code, INVALID_HANDLE);
    assert_eq!(run(id), OK);
    assert_eq!(run(id), BAD_STATE);
    assert_eq!(wnpd_job_result(id, 0).format, 2);
    let output = copy_result(id, 0);
    assert!(output.starts_with(&[0xff, 0xd8]));
    assert!(output.len() <= 45_000);
    let original = copy_result(id, 1);
    let after = copy_result(id, 2);
    assert_ne!(original, after);
    assert_eq!(wnpd_job_result(id, 2).format, 4);
    assert_eq!(wnpd_release(id), OK);
    assert_eq!(wnpd_release(id), INVALID_HANDLE);
    assert_eq!(wnpd_job_poll(id).code, INVALID_HANDLE);
}

#[test]
fn rgba_stride_alpha_orientation_limits_and_profile() {
    let _serial = SERIAL.lock().unwrap();
    let rgba = [
        50, 25, 0, 128, 100, 255, 40, 0, 9, 9, 9, 9, 10, 20, 30, 255, 40, 50, 60, 255,
    ];
    let session = take(unsafe {
        wnpd_session_open_rgba(rgba.as_ptr(), rgba.len(), 2, 2, 12, 6, 1, 0, null(), 0)
    });
    let job = take(image(session, 2, 16, DEFAULT));
    assert_eq!(run(job), OK);
    assert_eq!(
        copy_result(job, 0),
        [
            10, 20, 30, 255, 100, 50, 0, 128, 40, 50, 60, 255, 0, 0, 0, 0
        ]
    );
    assert_eq!(wnpd_release(job), OK);
    assert_eq!(wnpd_release(session), OK);
    assert_eq!(
        unsafe { wnpd_session_open_rgba(rgba.as_ptr(), rgba.len(), 2, 2, 6, 1, 0, 0, null(), 0) }
            .code,
        18
    );
    assert_eq!(
        unsafe { wnpd_session_open_rgba(rgba.as_ptr(), rgba.len(), 2, 2, 12, 9, 0, 0, null(), 0) }
            .code,
        19
    );
    assert_eq!(
        unsafe { wnpd_session_open_rgba(rgba.as_ptr(), rgba.len(), 2, 2, 12, 1, 0, 2, null(), 0) }
            .code,
        INVALID_ARGUMENT
    );

    let eight = [240, 90, 48, 255, 100, 230, 40, 255];
    let srgb = take(unsafe {
        wnpd_session_open_rgba(eight.as_ptr(), eight.len(), 2, 1, 8, 1, 0, 0, null(), 0)
    });
    let wide = take(unsafe {
        wnpd_session_open_rgba(
            eight.as_ptr(),
            eight.len(),
            2,
            1,
            8,
            1,
            0,
            1,
            P3.as_ptr(),
            P3.len(),
        )
    });
    let a = take(image(srgb, 2, 2, DEFAULT));
    let b = take(image(wide, 2, 2, DEFAULT));
    assert_eq!(run(a), OK);
    assert_eq!(run(b), OK);
    assert_eq!(copy_result(a, 0), eight);
    assert_ne!(copy_result(b, 0), eight);
    let encoded = take(open(P3_PNG));
    assert_eq!(wnpd_release(encoded), OK);
    for handle in [a, b, srgb, wide] {
        assert_eq!(wnpd_release(handle), OK);
    }
}

struct Callback {
    sources: Vec<&'static [u8]>,
    requested: Vec<u32>,
    published: Vec<u32>,
    trigger_cancel: bool,
    failed_publish: Option<u32>,
    handle: u64,
    during: (u32, u32, u32),
}

impl Callback {
    fn new(handle: u64, sources: Vec<&'static [u8]>) -> Self {
        Self {
            sources,
            handle,
            requested: Vec::new(),
            published: Vec::new(),
            trigger_cancel: false,
            failed_publish: None,
            during: (0, 0, 0),
        }
    }
}

unsafe extern "C" fn load(
    ctx: *mut c_void,
    index: u32,
    data: *mut u8,
    cap: usize,
    used: *mut usize,
) -> Status {
    let context = unsafe { &mut *ctx.cast::<Callback>() };
    let Some(input) = context.sources.get(index as usize) else {
        return 33;
    };
    if data.is_null() {
        context.requested.push(index);
        unsafe { used.write(input.len()) };
        return OK;
    }
    if cap != input.len() {
        return 33;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(input.as_ptr(), data, cap);
        used.write(cap);
    }
    OK
}

unsafe extern "C" fn publish(
    ctx: *mut c_void,
    index: u32,
    _: *const u8,
    size: usize,
    info: ResultInfo,
) -> Status {
    let context = unsafe { &mut *ctx.cast::<Callback>() };
    if size as u64 != info.bytes || context.failed_publish == Some(index) {
        return 34;
    }
    context.published.push(index);
    if context.trigger_cancel {
        context.during = (
            wnpd_job_poll(context.handle).state,
            wnpd_release(context.handle),
            wnpd_job_cancel(context.handle),
        );
    }
    OK
}

fn run_io(id: u64, io: &mut Callback, output: Option<Publish>) -> Status {
    unsafe { wnpd_job_run(id, (io as *mut Callback).cast(), Some(load), output) }
}

#[test]
fn pdf_and_batch_order_cancellation_and_callback_commit() {
    let _serial = SERIAL.lock().unwrap();
    let pdf = take(unsafe { wnpd_prepare_pdf(PDF_PLAN.as_ptr(), PDF_PLAN.len(), LIMITS) });
    assert_eq!(run(pdf), INVALID_ARGUMENT);
    assert_eq!(wnpd_job_poll(pdf).state, 1);
    let mut io = Callback::new(pdf, vec![SOURCE, P3_PNG]);
    assert_eq!(run_io(pdf, &mut io, None), OK);
    assert_eq!(io.requested, [1, 0]);
    assert_eq!(wnpd_job_result(pdf, 0).pages, 2);
    assert!(copy_result(pdf, 0).starts_with(b"%PDF-1.7"));
    assert_eq!(wnpd_release(pdf), OK);
    let batch = take(unsafe { wnpd_prepare_batch(4, DEFAULT.as_ptr(), DEFAULT.len(), LIMITS) });
    let mut io = Callback::new(batch, vec![SOURCE, b"corrupt", P3_PNG, SOURCE]);
    io.failed_publish = Some(0);
    io.trigger_cancel = true;
    assert_eq!(run_io(batch, &mut io, Some(publish)), status::CANCELLED);
    assert_eq!(io.requested, [0, 1, 2]);
    assert_eq!(io.published, [2]);
    assert_eq!(io.during, (2, BUSY, OK));
    assert_eq!(wnpd_job_poll(batch).batch_state, 4);
    assert_eq!(wnpd_job_item(batch, 0).error, 34);
    assert_eq!(wnpd_job_item(batch, 1).outcome, 2);
    assert_eq!(wnpd_job_item(batch, 2).outcome, 1);
    assert_eq!(wnpd_job_item(batch, 3).outcome, 4);
    assert_eq!(wnpd_release(batch), OK);
}

#[test]
fn failures_and_panic_containment_do_not_poison_lifecycle() {
    let _serial = SERIAL.lock().unwrap();
    assert_eq!(
        unsafe { wnpd_session_open(null(), 1) }.code,
        INVALID_ARGUMENT
    );
    assert_eq!(
        unsafe { wnpd_session_open(null(), MAX_INPUT_BYTES + 1) }.code,
        RESOURCE_LIMIT
    );
    for end in 1..18 {
        assert_ne!(open(&SOURCE[..end]).code, OK);
    }
    let handles: Vec<_> = (0..MAX_SESSIONS).map(|_| take(open(P3_PNG))).collect();
    assert_eq!(open(P3_PNG).code, RESOURCE_LIMIT);
    assert_eq!(image(handles[0], 1, 0, br#"{"version":999}"#).code, 24);
    let interrupted = take(image(handles[0], 1, 0, DEFAULT));
    assert_eq!(wnpd_job_cancel(interrupted), OK);
    assert_eq!(run(interrupted), status::CANCELLED);
    assert_eq!(wnpd_job_poll(interrupted).state, 5);
    assert_eq!(wnpd_release(interrupted), OK);
    let panic_job = take(job_handle(Task::Panic).unwrap());
    assert_eq!(run(panic_job), status::PANIC);
    assert_eq!(wnpd_job_poll(panic_job).state, 4);
    assert_eq!(wnpd_job_result(panic_job, 0).code, status::PANIC);
    assert_eq!(wnpd_release(panic_job), OK);
    let success = take(image(handles[0], 1, 0, DEFAULT));
    assert_eq!(run(success), OK);
    assert_eq!(wnpd_release(success), OK);
    for handle in handles {
        assert_eq!(wnpd_release(handle), OK);
    }
}

#[test]
fn cancellation_from_another_thread_releases_engine_and_job() {
    use std::sync::{
        Barrier,
        atomic::{AtomicUsize, Ordering},
    };
    struct Paused {
        entered: Barrier,
        release: Barrier,
        fills: AtomicUsize,
    }
    unsafe extern "C" fn blocking(
        context: *mut c_void,
        _: u32,
        dest: *mut u8,
        _: usize,
        used: *mut usize,
    ) -> Status {
        let pause = unsafe { &*context.cast::<Paused>() };
        if !dest.is_null() {
            pause.fills.fetch_add(1, Ordering::Relaxed);
            return 33;
        }
        pause.entered.wait();
        pause.release.wait();
        unsafe { used.write(SOURCE.len()) };
        OK
    }

    let _serial = SERIAL.lock().unwrap();
    let id = take(unsafe { wnpd_prepare_pdf(PDF_PLAN.as_ptr(), PDF_PLAN.len(), LIMITS) });
    let waiting = take(unsafe { wnpd_prepare_pdf(PDF_PLAN.as_ptr(), PDF_PLAN.len(), LIMITS) });
    let pause = Paused {
        entered: Barrier::new(2),
        release: Barrier::new(2),
        fills: AtomicUsize::new(0),
    };
    let statuses = std::thread::scope(|scope| {
        let worker = scope.spawn(|| unsafe {
            wnpd_job_run(
                id,
                (&pause as *const Paused).cast_mut().cast(),
                Some(blocking),
                None,
            )
        });
        pause.entered.wait();
        let competing_run = unsafe { wnpd_job_run(waiting, null_mut(), Some(load), None) };
        let during = (
            wnpd_job_poll(id).state,
            wnpd_release(id),
            wnpd_job_cancel(id),
            competing_run,
        );
        pause.release.wait();
        (during, worker.join().unwrap())
    });
    assert_eq!(statuses, ((2, BUSY, OK, BUSY), status::CANCELLED));
    assert_eq!(pause.fills.load(Ordering::Relaxed), 0);
    assert_eq!(wnpd_job_result(id, 0).code, status::CANCELLED);
    assert_eq!(wnpd_release(id), OK);
    let mut next = Callback::new(waiting, vec![SOURCE, SOURCE]);
    assert_eq!(run_io(waiting, &mut next, None), OK);
    assert_eq!(wnpd_release(waiting), OK);
}

#[test]
fn edit_history_undo_redo_and_prepared_output_are_immutable() {
    let _serial = SERIAL.lock().unwrap();
    let id = take(open(SOURCE));
    assert_eq!(wnpd_edit_state(id).code, BAD_STATE);
    let set = |edit, plan: &[u8]| unsafe { wnpd_edit_set(id, edit, plan.as_ptr(), plan.len()) };
    assert_eq!(set(1, DEFAULT), OK);
    assert_eq!(set(2, SOURCE_PLAN), OK);
    assert_eq!(wnpd_edit_state(id).can_undo, 1);
    let edited = take(wnpd_prepare_current(id, 2, 64));
    assert_eq!(wnpd_edit_step(id, 1), OK);
    assert_eq!(wnpd_edit_state(id).can_redo, 1);
    let initial = take(wnpd_prepare_current(id, 2, 64));
    assert_eq!(wnpd_edit_step(id, 2), OK);
    assert_eq!(
        set(2, br#"{"version":2,"output_size":{"width":0,"height":4}}"#),
        23
    );
    assert_eq!(run(edited), OK);
    assert_eq!(run(initial), OK);
    assert_ne!(copy_result(edited, 0), copy_result(initial, 0));
    assert_eq!(wnpd_edit_step(id, 2), status::NOT_FOUND);
    for handle in [edited, initial, id] {
        assert_eq!(wnpd_release(handle), OK);
    }
}
