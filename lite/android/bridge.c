#include <jni.h>
#include <stdlib.h>
#include <string.h>
extern char *twin_call(const char *);
extern void twin_free(char *);

JNIEXPORT jbyteArray JNICALL
Java_io_github_castleyu_twinsend_MainActivity_invoke(JNIEnv *env, jclass cls, jbyteArray input) {
    jsize n = (*env)->GetArrayLength(env, input);
    char *data = malloc((size_t)n + 1);
    if (!data) return NULL;
    (*env)->GetByteArrayRegion(env, input, 0, n, (jbyte*)data);
    data[n] = 0;
    char *value = twin_call(data);
    free(data);
    if (!value) return NULL;
    jsize len = (jsize)strlen(value);
    jbyteArray result = (*env)->NewByteArray(env, len);
    if (result) (*env)->SetByteArrayRegion(env, result, 0, len, (jbyte*)value);
    twin_free(value);
    return result;
}
