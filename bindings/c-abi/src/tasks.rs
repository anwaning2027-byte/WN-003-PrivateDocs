use crate::status::{self, BAD_STATE, INVALID_ARGUMENT, NOT_FOUND, NOT_READY, OK, Reply, Status};
use crate::{Item, Progress, ResultInfo};
use privatedocs_core::{
    BatchReport, BatchState, CancelToken, Comparison, Error, ImageInfo, ItemOutcome, Job,
    JobControl, JobLimits, JobPhase, JobProgress, OutputFormat, PdfPlan, Preview, Session,
    SingleImagePlan, VerifiedImage, VerifiedPdf, render_pdf, run_batch,
};
use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, MutexGuard};

pub type Load = unsafe extern "C" fn(*mut c_void, u32, *mut u8, usize, *mut usize) -> Status;
pub type Publish = unsafe extern "C" fn(*mut c_void, u32, *const u8, usize, ResultInfo) -> Status;

pub(crate) struct Io {
    pub context: *mut c_void,
    pub load: Option<Load>,
    pub publish: Option<Publish>,
}

impl Io {
    fn read(&self, index: usize, cancel: &CancelToken) -> privatedocs_core::Result<Vec<u8>> {
        let load = self.load.ok_or(Error::InputUnavailable)?;
        let mut length = 0;
        // The foreign callback writes only within the buffers provided for this call.
        let status = unsafe {
            load(
                self.context,
                index as u32,
                std::ptr::null_mut(),
                0,
                &mut length,
            )
        };
        check_callback(status, Error::InputUnavailable)?;
        if length == 0 {
            return Err(Error::InvalidImage);
        }
        if length > privatedocs_core::MAX_INPUT_BYTES {
            return Err(Error::ResourceLimit);
        }
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let mut bytes = vec![0; length];
        let mut received = 0;
        let status = unsafe {
            load(
                self.context,
                index as u32,
                bytes.as_mut_ptr(),
                bytes.len(),
                &mut received,
            )
        };
        check_callback(status, Error::InputUnavailable)?;
        if received != length {
            return Err(Error::InputUnavailable);
        }
        Ok(bytes)
    }

    fn commit(&self, index: usize, image: &VerifiedImage) -> privatedocs_core::Result<()> {
        let publish = self.publish.ok_or(Error::PublishFailed)?;
        let bytes = image.bytes();
        // The borrowed bytes remain valid until the callback returns.
        let status = unsafe {
            publish(
                self.context,
                index as u32,
                bytes.as_ptr(),
                bytes.len(),
                image_info(image.info()),
            )
        };
        check_callback(status, Error::PublishFailed)
    }
}

fn check_callback(code: Status, error: Error) -> privatedocs_core::Result<()> {
    match code {
        OK => Ok(()),
        status::CANCELLED => Err(Error::Cancelled),
        _ => Err(error),
    }
}

pub(crate) enum Mode {
    Export,
    Preview(u32),
    Compare(u32),
}

pub(crate) enum Task {
    Single {
        session: Arc<Session>,
        job: Job,
        mode: Mode,
    },
    Pdf(PdfPlan, JobLimits),
    Batch {
        count: usize,
        plan: SingleImagePlan,
        limits: JobLimits,
    },
    #[cfg(test)]
    Panic,
}

impl Task {
    fn total(&self) -> usize {
        match self {
            Self::Pdf(plan, _) => plan.pages.len(),
            Self::Batch { count, .. } => *count,
            _ => 1,
        }
    }

    fn check_io(&self, io: &Io) -> Reply<()> {
        let expected = match self {
            Self::Pdf(..) => (true, false),
            Self::Batch { .. } => (true, true),
            _ => (false, false),
        };
        if expected == (io.load.is_some(), io.publish.is_some()) {
            Ok(())
        } else {
            Err(INVALID_ARGUMENT)
        }
    }

    fn execute(self, io: Io, control: &mut JobControl<'_>) -> privatedocs_core::Result<Product> {
        let cancel = control.cancel;
        match self {
            Self::Single { session, job, mode } => {
                (control.progress)(JobProgress {
                    phase: JobPhase::Processing,
                    completed: 0,
                    total: 1,
                });
                match mode {
                    Mode::Export => session.export(&job, control.cancel).map(Product::Image),
                    Mode::Preview(edge) => session
                        .preview(&job, edge, control.cancel)
                        .map(Product::Preview),
                    Mode::Compare(edge) => session
                        .compare(&job, edge, control.cancel)
                        .map(Product::Comparison),
                }
            }
            Self::Pdf(plan, limits) => {
                render_pdf(&plan, limits, |index| io.read(index, cancel), control).map(Product::Pdf)
            }
            Self::Batch {
                count,
                plan,
                limits,
            } => run_batch(
                count,
                &plan,
                limits,
                |index| io.read(index, cancel),
                |index, image| io.commit(index, image),
                control,
            )
            .map(Product::Batch),
            #[cfg(test)]
            Self::Panic => panic!("ABI boundary test"),
        }
    }
}

enum Product {
    Image(VerifiedImage),
    Preview(Preview),
    Comparison(Comparison),
    Pdf(VerifiedPdf),
    Batch(BatchReport),
}

impl Product {
    fn bytes(&self, slot: u32) -> Reply<(&[u8], ResultInfo)> {
        match (self, slot) {
            (Self::Image(image), 0) => Ok((image.bytes(), image_info(image.info()))),
            (Self::Preview(preview), 0)
            | (
                Self::Comparison(Comparison {
                    before: preview, ..
                }),
                1,
            )
            | (Self::Comparison(Comparison { after: preview, .. }), 2) => {
                let size = preview.size();
                let data = preview.rgba();
                Ok((
                    data,
                    ResultInfo {
                        format: 4,
                        width: size.width,
                        height: size.height,
                        bytes: data.len() as u64,
                        ..ResultInfo::default()
                    },
                ))
            }
            (Self::Comparison(comparison), 0) => Ok((
                comparison.output.bytes(),
                image_info(comparison.output.info()),
            )),
            (Self::Pdf(pdf), 0) => Ok((
                pdf.bytes(),
                ResultInfo {
                    format: 5,
                    bytes: pdf.info().bytes as u64,
                    pages: pdf.info().page_count as u32,
                    ..ResultInfo::default()
                },
            )),
            _ => Err(NOT_FOUND),
        }
    }
}

fn image_info(info: &ImageInfo) -> ResultInfo {
    let format = match info.format {
        OutputFormat::Png => 1,
        OutputFormat::Jpeg => 2,
        OutputFormat::Webp => 3,
    };
    ResultInfo {
        format,
        width: info.size.width,
        height: info.size.height,
        bytes: info.bytes as u64,
        ..ResultInfo::default()
    }
}

struct Inner {
    task: Option<Task>,
    progress: Progress,
    product: Option<Product>,
}

pub(crate) struct Entry {
    control: CancelToken,
    inner: Mutex<Inner>,
}

impl Entry {
    pub(crate) fn new(task: Task) -> Self {
        let total = task.total() as u32;
        Self {
            control: CancelToken::default(),
            inner: Mutex::new(Inner {
                task: Some(task),
                product: None,
                progress: Progress {
                    total,
                    state: 1,
                    ..Progress::default()
                },
            }),
        }
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn poll(&self) -> Progress {
        self.inner().progress
    }

    pub(crate) fn retire(&self) -> Reply<()> {
        let mut inner = self.inner();
        if inner.progress.state == 2 {
            return Err(status::BUSY);
        }
        inner.task = None;
        Ok(())
    }

    pub(crate) fn cancel(&self) -> Reply<()> {
        let inner = self.inner();
        if inner.progress.state > 2 {
            return Err(BAD_STATE);
        }
        self.control.cancel();
        Ok(())
    }

    pub(crate) fn run(&self, io: Io) -> Reply<()> {
        let task = {
            let mut inner = self.inner();
            inner.task.as_ref().ok_or(BAD_STATE)?.check_io(&io)?;
            let task = inner.task.take().ok_or(BAD_STATE)?;
            inner.progress.state = 2;
            task
        };
        let single = matches!(task, Task::Single { .. });
        let execution = catch_unwind(AssertUnwindSafe(|| {
            let mut progress = |event: JobProgress| {
                let mut inner = self.inner();
                inner.progress.completed = event.completed as u32;
                inner.progress.phase = match event.phase {
                    JobPhase::Processing => 1,
                    JobPhase::Verifying => 2,
                    JobPhase::Finished => 3,
                };
            };
            let mut control = JobControl {
                cancel: &self.control,
                progress: &mut progress,
            };
            task.execute(io, &mut control)
        }));
        let mut inner = self.inner();
        let code = match execution {
            Ok(Ok(product))
                if self.control.is_cancelled() && !matches!(&product, Product::Batch(_)) =>
            {
                status::CANCELLED
            }
            Ok(Ok(product)) => {
                let mut code = OK;
                if let Product::Batch(batch) = &product {
                    inner.progress.batch_state = match batch.state {
                        BatchState::Complete => 1,
                        BatchState::Partial => 2,
                        BatchState::Failed => 3,
                        BatchState::Cancelled => {
                            code = status::CANCELLED;
                            4
                        }
                    };
                    inner.progress.published_bytes = batch.published_bytes as u64;
                }
                inner.product = Some(product);
                code
            }
            Ok(Err(err)) => status::code(err),
            Err(_) => status::PANIC,
        };
        inner.progress.state = match code {
            OK => 3,
            status::CANCELLED => 5,
            _ => 4,
        };
        inner.progress.phase = 3;
        inner.progress.error = code;
        if single && code == OK {
            inner.progress.completed = 1;
        }
        if code == OK { Ok(()) } else { Err(code) }
    }

    pub(crate) fn select_bytes<T>(
        &self,
        slot: u32,
        copy: impl FnOnce(&[u8], ResultInfo) -> Reply<T>,
    ) -> Reply<T> {
        let inner = self.inner();
        let (bytes, info) = inner
            .product
            .as_ref()
            .ok_or_else(|| no_result(inner.progress))?
            .bytes(slot)?;
        copy(bytes, info)
    }

    pub(crate) fn item(&self, index: usize) -> Reply<Item> {
        let inner = self.inner();
        let product = inner
            .product
            .as_ref()
            .ok_or_else(|| no_result(inner.progress))?;
        let Product::Batch(report) = product else {
            return Err(NOT_FOUND);
        };
        let status = report.items.get(index).ok_or(NOT_FOUND)?;
        let mut item = Item::default();
        match status {
            ItemOutcome::Published(info) => {
                item.outcome = 1;
                item.image = image_info(info);
            }
            ItemOutcome::Failed(error) => {
                item.outcome = 2;
                item.error = status::code(*error);
            }
            ItemOutcome::Cancelled => {
                item.outcome = 3;
                item.error = status::CANCELLED;
            }
            ItemOutcome::NotStarted => item.outcome = 4,
        }
        Ok(item)
    }
}

fn no_result(progress: Progress) -> Status {
    if progress.state <= 2 {
        NOT_READY
    } else if progress.error != OK {
        progress.error
    } else {
        NOT_FOUND
    }
}
