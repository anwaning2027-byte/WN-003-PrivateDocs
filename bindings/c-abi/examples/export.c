#include "wanning_privatedocs.h"
#include <stdlib.h>

/* Caller owns source and, on success, frees the returned *out with free(). */
wnpd_status example_export_png(const uint8_t *source, size_t length,
                               uint8_t **out, size_t *out_length) {
    static const uint8_t plan[] = "{\"version\":2}";
    if (out == NULL || out_length == NULL) return WNPD_INVALID_ARGUMENT;
    *out = NULL;
    *out_length = 0;
    wnpd_handle session = wnpd_session_open(source, length);
    if (session.code != WNPD_OK) return session.code;

    wnpd_handle job = wnpd_prepare_image(session.id, WNPD_EXPORT, 0, plan, sizeof(plan) - 1);
    wnpd_release(session.id);
    if (job.code != WNPD_OK) return job.code;

    wnpd_status status = wnpd_job_run(job.id, NULL, NULL, NULL);
    if (status == WNPD_OK) {
        wnpd_result result = wnpd_job_result(job.id, WNPD_PRIMARY);
        status = result.code;
        if (status == WNPD_OK && (result.bytes == 0 || result.bytes > SIZE_MAX))
            status = WNPD_RESOURCE_LIMIT;
        if (status == WNPD_OK) {
            size_t size = (size_t)result.bytes;
            uint8_t *buffer = malloc(size);
            if (buffer == NULL) status = WNPD_RESOURCE_LIMIT;
            else {
                wnpd_copied copied = wnpd_job_copy(job.id, WNPD_PRIMARY, 0, buffer, size);
                status = copied.code;
                if (status == WNPD_OK && copied.bytes != size) status = WNPD_INTERNAL;
                if (status == WNPD_OK) {
                    *out = buffer;
                    *out_length = size;
                } else free(buffer);
            }
        }
    }
    wnpd_release(job.id);
    return status;
}
