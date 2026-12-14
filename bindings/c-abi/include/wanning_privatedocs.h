#ifndef WANNING_PRIVATEDOCS_H
#define WANNING_PRIVATEDOCS_H
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef uint32_t wnpd_status;
typedef uint64_t wnpd_id;

/* Function/struct status codes. Callback success is WNPD_OK. */
enum {
    WNPD_OK = 0, WNPD_INVALID_ARGUMENT = 1, WNPD_INVALID_HANDLE = 2,
    WNPD_BUSY = 3, WNPD_NOT_READY = 4, WNPD_BAD_STATE = 5, WNPD_NOT_FOUND = 6,
    WNPD_PANIC = 7,
    WNPD_UNSUPPORTED_FORMAT = 16, WNPD_UNSUPPORTED_IMAGE = 17, WNPD_INVALID_IMAGE = 18,
    WNPD_INVALID_ORIENTATION = 19, WNPD_INVALID_COLOR_PROFILE = 20,
    WNPD_UNSUPPORTED_COLOR_PROFILE = 21, WNPD_RESOURCE_LIMIT = 22,
    WNPD_INVALID_PLAN = 23, WNPD_UNSUPPORTED_PLAN_VERSION = 24, WNPD_STALE_JOB = 25,
    WNPD_MISSING_GLYPH = 26, WNPD_WATERMARK_DOES_NOT_FIT = 27, WNPD_CANCELLED = 28,
    WNPD_OUTPUT_ENCODING = 29, WNPD_OUTPUT_VALIDATION = 30,
    WNPD_TARGET_AT_REQUESTED_SIZE = 31, WNPD_TARGET_NOT_REACHED = 32,
    WNPD_INPUT_UNAVAILABLE = 33, WNPD_PUBLISH_FAILED = 34,
    WNPD_WORKING_MEMORY_LIMIT = 35, WNPD_OUTPUT_LIMIT = 36, WNPD_INTERNAL = 37
};

enum {
    WNPD_CAP_JPEG = 1u << 0, WNPD_CAP_PNG = 1u << 1, WNPD_CAP_WEBP = 1u << 2,
    WNPD_CAP_RGBA = 1u << 3, WNPD_CAP_PDF = 1u << 4, WNPD_CAP_BATCH = 1u << 5
};
enum { WNPD_ALPHA_STRAIGHT = 0, WNPD_ALPHA_PREMULTIPLIED = 1 };
enum { WNPD_COLOR_SRGB = 0, WNPD_COLOR_RGB_ICC = 1 };
enum { WNPD_EXPORT = 1, WNPD_PREVIEW = 2, WNPD_COMPARE = 3 };
enum { WNPD_EDIT_RESET = 1, WNPD_EDIT_APPLY = 2 };
enum { WNPD_UNDO = 1, WNPD_REDO = 2 };
enum { WNPD_PRIMARY = 0, WNPD_BEFORE = 1, WNPD_AFTER = 2 };
enum { WNPD_PNG = 1, WNPD_JPEG = 2, WNPD_WEBP = 3, WNPD_RGBA = 4, WNPD_PDF = 5 };
enum {
    WNPD_READY = 1, WNPD_RUNNING = 2, WNPD_DONE = 3, WNPD_FAILED = 4, WNPD_STOPPED = 5
};
enum { WNPD_PROCESSING = 1, WNPD_VERIFYING = 2, WNPD_FINISHED = 3 };
enum {
    WNPD_BATCH_COMPLETE = 1, WNPD_BATCH_PARTIAL = 2,
    WNPD_BATCH_FAILED = 3, WNPD_BATCH_CANCELLED = 4
};
enum {
    WNPD_ITEM_PUBLISHED = 1, WNPD_ITEM_FAILED = 2,
    WNPD_ITEM_CANCELLED = 3, WNPD_ITEM_NOT_STARTED = 4
};

typedef struct {
    wnpd_id id;
    wnpd_status code;
    uint32_t reserved;
} wnpd_handle;

typedef struct {
    uint32_t flags, max_edge;
    uint64_t max_pixels, max_input_bytes, max_raw_bytes, max_pdf_bytes, max_working_bytes;
    uint32_t max_items, max_sessions, max_jobs, single_plan_version, pdf_plan_version, max_icc_bytes;
} wnpd_caps;

typedef struct {
    wnpd_status code;
    uint32_t state, phase, completed, total;
    wnpd_status error;
    uint32_t batch_state, reserved;
    uint64_t published_bytes;
} wnpd_progress;

typedef struct {
    uint64_t bytes;
    wnpd_status code;
    uint32_t format, width, height, pages, reserved;
} wnpd_result;

typedef struct {
    wnpd_result image;
    wnpd_status code;
    uint32_t outcome;
    wnpd_status error;
    uint32_t reserved;
} wnpd_item;

typedef struct {
    uint64_t bytes;
    wnpd_status code;
    uint32_t reserved;
} wnpd_copied;

typedef struct {
    uint64_t max_working_bytes, max_output_bytes;
    uint32_t max_items, reserved;
} wnpd_limits;

typedef struct {
    wnpd_status code;
    uint32_t can_undo, can_redo, reserved;
} wnpd_edit;

/* Pointers must refer to live storage for the stated length during a call.
 * A zero-length span may be NULL. Output spans are writable and cannot alias
 * published or Rust-owned bytes. All structs use the platform C ABI alignment.
 *
 * Load is called first with NULL, 0 and writes the immutable input size to used.
 * It is then called with a writable buffer of that size and must fill it and set
 * used to the same length. Publish borrows already verified image bytes until
 * return. On error the sink must leave the item unpublished. Callbacks may
 * return WNPD_CANCELLED, or any nonzero code for an input/publish failure.
 * Callbacks run synchronously on the caller's thread. Poll/cancel are permitted
 * during a callback. Foreign exceptions/longjmp must stay inside the callback.
 */
typedef wnpd_status (*wnpd_load_fn)(void *context, uint32_t index, uint8_t *dest,
                                    size_t capacity, size_t *used);
typedef wnpd_status (*wnpd_publish_fn)(void *context, uint32_t index, const uint8_t *data,
                                       size_t length, wnpd_result info);

/* ABI packed major:minor in 16-bit fields. Core SemVer fields are 8-bit each. */
uint32_t wnpd_abi_version(void);
uint32_t wnpd_core_version(void);
wnpd_caps wnpd_capabilities(void);

wnpd_handle wnpd_session_open(const uint8_t *data, size_t length);
/* 1..8 uses EXIF orientation semantics. Use 1 for already oriented pixels. */
wnpd_handle wnpd_session_open_rgba(const uint8_t *data, size_t length, uint32_t width,
                                  uint32_t height, size_t stride, uint32_t orientation,
                                  uint32_t alpha, uint32_t color, const uint8_t *icc,
                                  size_t icc_length);
wnpd_result wnpd_session_info(wnpd_id session);
wnpd_handle wnpd_prepare_image(wnpd_id session, uint32_t mode, uint32_t preview_edge,
                               const uint8_t *json, size_t length);
wnpd_status wnpd_edit_set(wnpd_id session, uint32_t edit, const uint8_t *json, size_t length);
wnpd_status wnpd_edit_step(wnpd_id session, uint32_t direction);
wnpd_edit wnpd_edit_state(wnpd_id session);
wnpd_handle wnpd_prepare_current(wnpd_id session, uint32_t mode, uint32_t preview_edge);
wnpd_handle wnpd_prepare_pdf(const uint8_t *json, size_t length, wnpd_limits limits);
wnpd_handle wnpd_prepare_batch(uint32_t count, const uint8_t *json, size_t length,
                               wnpd_limits limits);
/* Run on a worker. Single-image runs use NULL callbacks. PDF uses only load.
 * Batch uses both. An admission/argument failure leaves the job runnable. */
wnpd_status wnpd_job_run(wnpd_id job, void *context, wnpd_load_fn load, wnpd_publish_fn publish);
wnpd_status wnpd_job_cancel(wnpd_id job);
wnpd_progress wnpd_job_poll(wnpd_id job);
wnpd_result wnpd_job_result(wnpd_id job, uint32_t slot);
wnpd_copied wnpd_job_copy(wnpd_id job, uint32_t slot, uint64_t offset, uint8_t *dest,
                          size_t capacity);
wnpd_item wnpd_job_item(wnpd_id job, uint32_t index);
/* Release an idle/terminal job or a session. Running jobs return WNPD_BUSY. */
wnpd_status wnpd_release(wnpd_id handle);

#ifdef __cplusplus
}
#endif
#endif
