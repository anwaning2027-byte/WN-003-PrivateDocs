use privatedocs_core::Error;

pub type Status = u32;
pub const OK: Status = 0;
pub const INVALID_ARGUMENT: Status = 1;
pub const INVALID_HANDLE: Status = 2;
pub const BUSY: Status = 3;
pub const NOT_READY: Status = 4;
pub const BAD_STATE: Status = 5;
pub const NOT_FOUND: Status = 6;
pub const PANIC: Status = 7;

pub(crate) fn code(error: Error) -> Status {
    match error {
        Error::UnsupportedFormat => 16,
        Error::UnsupportedImage => 17,
        Error::InvalidImage => 18,
        Error::InvalidOrientation => 19,
        Error::InvalidColorProfile => 20,
        Error::UnsupportedColorProfile => 21,
        Error::ResourceLimit => 22,
        Error::InvalidPlan => 23,
        Error::UnsupportedPlanVersion => 24,
        Error::StaleJob => 25,
        Error::MissingGlyph => 26,
        Error::WatermarkDoesNotFit => 27,
        Error::Cancelled => 28,
        Error::OutputEncoding => 29,
        Error::OutputValidation => 30,
        Error::TargetAtRequestedSize => 31,
        Error::TargetNotReached => 32,
        Error::InputUnavailable => 33,
        Error::PublishFailed => 34,
        Error::WorkingMemoryLimit => 35,
        Error::OutputLimit => 36,
        Error::Internal => 37,
    }
}

pub const CANCELLED: Status = 28;
pub const RESOURCE_LIMIT: Status = 22;
pub type Reply<T> = Result<T, Status>;
