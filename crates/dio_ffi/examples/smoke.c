/* Build: cc smoke.c -I../include -L<dir with libdiorama> -ldiorama -o smoke
 * Checks the library loads, links and answers; needs no model. */
#include <stdio.h>
#include <string.h>
#include "diorama.h"

int main(void) {
    printf("diorama %s, protocol %d\n", dio_version(), dio_protocol_version());
    char *err = NULL;
    DioEngine *e = dio_engine_start("{\"protocol\":99,\"cards_dir\":\"/x\",\"user\":\"user_00000001\"}", &err);
    if (e != NULL || err == NULL || strstr(err, "start_failed") == NULL) {
        fprintf(stderr, "expected a start_failed error\n");
        return 1;
    }
    printf("refused as expected: %s\n", err);
    dio_string_free(err);
    char *r = dio_engine_send(NULL, "{\"type\":\"cancel\"}");
    printf("null handle: %s\n", r);
    dio_string_free(r);
    return 0;
}
