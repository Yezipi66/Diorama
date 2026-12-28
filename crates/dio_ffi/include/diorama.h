/*
 * Diorama engine C ABI.
 *
 * Seven functions; every structured value is UTF-8 JSON. The protocol
 * (commands, events, fields) is documented in docs/design/ENGINE_PROTOCOL.md
 * and versioned by dio_protocol_version(). Adding a JSON field is never a
 * breaking change, so this header is meant to stay as it is.
 *
 * Memory: every char* returned by this library, except dio_version(), must
 * be released with dio_string_free(), never with the host's own free().
 *
 * Threads: one thread may block in dio_engine_poll() while another calls
 * dio_engine_send(). After dio_engine_free() the handle is gone.
 */
#ifndef DIORAMA_H
#define DIORAMA_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct DioEngine DioEngine;

/* Library version, static, do not free. */
const char *dio_version(void);

/* Protocol version this library speaks (0 during the experimental phase). */
int32_t dio_protocol_version(void);

/* Start one conversation from a start request JSON.
 * Returns NULL on failure; when error_out is non-NULL it then receives an
 * error JSON ({"ok":false,"error":{"code","message"}}) to dio_string_free(). */
DioEngine *dio_engine_start(const char *request_json, char **error_out);

/* Run one command ({"type":"say","text":...} / {"type":"cancel"} /
 * {"type":"end_input"}). Returns a result JSON to dio_string_free(). */
char *dio_engine_send(DioEngine *engine, const char *command_json);

/* Wait up to timeout_ms for the next event JSON. Returns NULL on timeout,
 * and always NULL after the "ended" event has been returned. */
char *dio_engine_poll(DioEngine *engine, uint32_t timeout_ms);

/* Stop (cancelling a round in progress) and release the engine. NULL is a no-op. */
void dio_engine_free(DioEngine *engine);

/* Release a string returned by this library. NULL is a no-op. */
void dio_string_free(char *s);

#ifdef __cplusplus
}
#endif

#endif /* DIORAMA_H */
