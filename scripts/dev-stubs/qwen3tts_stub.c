// Dev stub of the qwen3-tts.cpp shared library (qwen3tts) — LOCAL
// development/testing of the qwen3-local feature without building the
// real GGML runtime. Every entry point fails softly: creation succeeds
// for any non-empty model dir, synthesis returns NULL (the engine then
// reports an error), embeddings/cloning report failure.
//
// The signatures mirror the extern block in src/qwen3_local_engine.rs
// (the 2026-11 C ABI: synthesis returns Qwen3TtsAudio*, streaming takes
// a chunk callback). Keep them in step when the ABI moves.
// Build:  cc -shared -fPIC -o build/libqwen3tts.so qwen3tts_stub.c
// Use:    QWEN3_TTS_LIB=/path/to/this/dir cargo check --features qwen3-local
#include <stdlib.h>
#include <string.h>

typedef struct { char _[8]; } Qwen3Tts;
typedef struct { char _[16]; } Qwen3TtsAudio;
typedef int (*Qwen3StreamCallback)(const float *, int, void *);

// Mirror of the hand-declared Qwen3TtsParams in qwen3_local_engine.rs
// (40 bytes; the ref_code_path pointer sits at offset 32 — the ABI pin
// there exists because a short struct makes default_params corrupt the
// stack; this stub must never be shorter).
typedef struct {
    int max_audio_tokens;
    float temperature;
    float top_p;
    int top_k;
    int n_threads;
    float repetition_penalty;
    int language_id;
    const char *ref_code_path;
} Qwen3TtsParams;
_Static_assert(sizeof(Qwen3TtsParams) == 40, "Qwen3TtsParams ABI drift");
_Static_assert(__builtin_offsetof(Qwen3TtsParams, ref_code_path) == 32, "field reorder");

void qwen3_tts_default_params(Qwen3TtsParams *p) {
    // Field-for-field the real library's defaults (qwen3tts_c_api.cpp):
    // n_threads is ALWAYS reset to 4 here (create ignores its argument;
    // the count is per-call via params, and the engine re-applies the
    // credential after this call), and ref_code_path is left untouched.
    if (!p) return;
    p->max_audio_tokens = 4096;
    p->temperature = 0.9f;
    p->top_p = 1.0f;
    p->top_k = 50;
    p->n_threads = 4;
    p->repetition_penalty = 1.05f;
    p->language_id = 2050; // en
}
Qwen3Tts *qwen3_tts_create(const char *model_dir, int n_threads) {
    (void)n_threads;
    if (!model_dir || !*model_dir) return NULL;
    return calloc(1, sizeof(Qwen3Tts));
}
int qwen3_tts_is_loaded(const Qwen3Tts *tts) { return tts != NULL; }
int qwen3_tts_sample_rate(const Qwen3Tts *tts) { (void)tts; return 24000; }
void qwen3_tts_free_audio(Qwen3TtsAudio *a) { free(a); }
void qwen3_tts_destroy(Qwen3Tts *t) { free(t); }

Qwen3TtsAudio *qwen3_tts_synthesize(Qwen3Tts *t, const char *text, const void *p) {
    (void)t; (void)text; (void)p; return NULL;
}
Qwen3TtsAudio *qwen3_tts_synthesize_with_voice_file(Qwen3Tts *t, const char *text, const char *wav, const void *p) {
    (void)t; (void)text; (void)wav; (void)p; return NULL;
}
Qwen3TtsAudio *qwen3_tts_synthesize_with_voice_samples(Qwen3Tts *t, const char *text, const float *s, int n, const void *p) {
    (void)t; (void)text; (void)s; (void)n; (void)p; return NULL;
}
Qwen3TtsAudio *qwen3_tts_synthesize_with_embedding(Qwen3Tts *t, const char *text, const float *e, int n, const void *p) {
    (void)t; (void)text; (void)e; (void)n; (void)p; return NULL;
}
Qwen3TtsAudio *qwen3_tts_synthesize_in_context(Qwen3Tts *t, const char *text, const char *ref, const char *ref_text, const void *p) {
    (void)t; (void)text; (void)ref; (void)ref_text; (void)p; return NULL;
}
Qwen3TtsAudio *qwen3_tts_synthesize_streaming(Qwen3Tts *t, const char *text, const void *p,
                                               Qwen3StreamCallback cb, void *ud) {
    (void)t; (void)text; (void)p; (void)cb; (void)ud; return NULL;
}
Qwen3TtsAudio *qwen3_tts_synthesize_in_context_streaming(Qwen3Tts *t, const char *text, const char *ref,
                                                         const char *ref_text, const void *p,
                                                         Qwen3StreamCallback cb, void *ud) {
    (void)t; (void)text; (void)ref; (void)ref_text; (void)p; (void)cb; (void)ud; return NULL;
}
int qwen3_tts_extract_embedding_file(Qwen3Tts *t, const char *wav, float *emb, int n) {
    (void)t; (void)wav; (void)emb; (void)n; return -1;
}
const char *qwen3_tts_get_error(const Qwen3Tts *tts) {
    (void)tts;
    return "qwen3 stub: synthesis not implemented";
}
