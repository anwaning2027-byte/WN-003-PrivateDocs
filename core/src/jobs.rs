use crate::{CancelToken, Error, ImageInfo, Result, Session, SingleImagePlan, Size, VerifiedImage};

pub const MAX_JOB_ITEMS: usize = 64;
pub const MAX_WORKING_BYTES: usize = 256 * 1024 * 1024;
pub const MAX_PDF_BYTES: usize = 32 * 1024 * 1024;
const SCRATCH_BYTES: usize = 4 * 1024 * 1024;
const BYTES_PER_PIXEL: usize = 40;

/// Admission limits for one synchronous multi-image job. Input storage and copies
/// made by the caller or sink are the caller's responsibility.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JobLimits {
    pub max_items: usize,
    pub max_working_bytes: usize,
    pub max_output_bytes: usize,
}

impl Default for JobLimits {
    fn default() -> Self {
        Self {
            max_items: MAX_JOB_ITEMS,
            max_working_bytes: MAX_WORKING_BYTES,
            max_output_bytes: MAX_PDF_BYTES,
        }
    }
}

impl JobLimits {
    pub(crate) fn check(self, count: usize) -> Result<()> {
        if count == 0
            || self.max_items == 0
            || self.max_working_bytes == 0
            || self.max_output_bytes == 0
        {
            return Err(Error::InvalidPlan);
        }
        if count > self.max_items.min(MAX_JOB_ITEMS) || self.max_working_bytes > MAX_WORKING_BYTES {
            return Err(Error::ResourceLimit);
        }
        Ok(())
    }

    pub(crate) fn admit(
        self,
        input_bytes: usize,
        source: Size,
        output: Size,
        retained: usize,
    ) -> Result<()> {
        let pixels = |size: Size| u64::from(size.width) * u64::from(size.height);
        let reserve = u64::from(BYTES_PER_PIXEL as u32) * pixels(source).max(pixels(output))
            + SCRATCH_BYTES as u64
            + input_bytes as u64
            + retained as u64;
        if reserve > self.max_working_bytes as u64 {
            return Err(Error::WorkingMemoryLimit);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobPhase {
    Processing,
    Verifying,
    Finished,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JobProgress {
    pub phase: JobPhase,
    pub completed: usize,
    pub total: usize,
}

pub struct JobControl<'a> {
    pub cancel: &'a CancelToken,
    pub progress: &'a mut dyn FnMut(JobProgress),
}

impl JobControl<'_> {
    pub(crate) fn notify(&mut self, phase: JobPhase, completed: usize, total: usize) {
        (self.progress)(JobProgress {
            phase,
            completed,
            total,
        });
    }

    pub(crate) fn checkpoint(
        &mut self,
        phase: JobPhase,
        completed: usize,
        total: usize,
    ) -> Result<()> {
        self.notify(phase, completed, total);
        self.cancel.check()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ItemOutcome {
    Published(ImageInfo),
    Failed(Error),
    Cancelled,
    NotStarted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchState {
    Complete,
    Partial,
    Failed,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatchReport {
    pub state: BatchState,
    pub items: Vec<ItemOutcome>,
    pub published_bytes: usize,
}

/// Loads inputs in order and calls the sink only with a complete, verified image.
/// Ok from the sink commits that item. Err must leave it unpublished. The core
/// retains only result information and cannot roll back previously committed items.
pub fn run_batch<B: AsRef<[u8]>>(
    count: usize,
    plan: &SingleImagePlan,
    limits: JobLimits,
    mut load: impl FnMut(usize) -> Result<B>,
    mut publish: impl FnMut(usize, &VerifiedImage) -> Result<()>,
    control: &mut JobControl<'_>,
) -> Result<BatchReport> {
    limits.check(count)?;
    plan.validate_parameters()?;
    let mut items = Vec::with_capacity(count);
    let mut published_bytes = 0usize;
    let mut published = 0;
    let mut cancelled = false;
    for index in 0..count {
        if control
            .checkpoint(JobPhase::Processing, index, count)
            .is_err()
        {
            cancelled = true;
            break;
        }
        let result = (|| {
            let session = open_item(load(index)?, plan, limits, 0, control.cancel)?;
            let job = session.prepare_single(plan.clone())?;
            let output = session.export(&job, control.cancel)?;
            drop(session);
            let next = published_bytes
                .checked_add(output.info().bytes)
                .ok_or(Error::OutputLimit)?;
            if next > limits.max_output_bytes {
                return Err(Error::OutputLimit);
            }
            control.cancel.check()?;
            publish(index, &output)?;
            published_bytes = next;
            Ok(output.info().clone())
        })();
        match result {
            Ok(info) => {
                published += 1;
                items.push(ItemOutcome::Published(info));
            }
            Err(error) if error == Error::Cancelled || control.cancel.check().is_err() => {
                items.push(ItemOutcome::Cancelled);
                cancelled = true;
                break;
            }
            Err(error) => items.push(ItemOutcome::Failed(error)),
        }
    }
    let completed = items.len() - usize::from(items.last() == Some(&ItemOutcome::Cancelled));
    items.resize(count, ItemOutcome::NotStarted);
    let state = if cancelled {
        BatchState::Cancelled
    } else if published == count {
        BatchState::Complete
    } else if published == 0 {
        BatchState::Failed
    } else {
        BatchState::Partial
    };
    control.notify(JobPhase::Finished, completed, count);
    Ok(BatchReport {
        state,
        items,
        published_bytes,
    })
}

pub(crate) fn open_item(
    item: impl AsRef<[u8]>,
    plan: &SingleImagePlan,
    limits: JobLimits,
    retained: usize,
    cancel: &CancelToken,
) -> Result<Session> {
    let bytes = item.as_ref();
    cancel.check()?;
    let image = crate::input::normalize_admitted(bytes, |source| {
        let output = plan.validate(source)?;
        limits.admit(bytes.len(), source, output, retained)?;
        cancel.check()
    })?;
    drop(item);
    cancel.check()?;
    Ok(Session {
        image,
        source_id: crate::revision()?,
    })
}
