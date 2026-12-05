// Test double for the 19 sherpa-onnx C API functions used by kws/driver.c.
// Kept next to c-api.h so signature drift breaks the CI build immediately.
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "c-api.h"

struct SherpaOnnxKeywordSpotter { int dummy; };
struct SherpaOnnxOnlineStream { FILE *dump; };
struct SherpaOnnxVoiceActivityDetector { int detected; float rms_thr; };

const SherpaOnnxKeywordSpotter *SherpaOnnxCreateKeywordSpotter(
    const SherpaOnnxKeywordSpotterConfig *config) {
  (void)config;
  return (const SherpaOnnxKeywordSpotter *)calloc(1, sizeof(struct SherpaOnnxKeywordSpotter));
}

void SherpaOnnxDestroyKeywordSpotter(const SherpaOnnxKeywordSpotter *spotter) {
  free((void *)spotter);
}

static const SherpaOnnxOnlineStream *create_stream(void) {
  struct SherpaOnnxOnlineStream *s =
      (struct SherpaOnnxOnlineStream *)calloc(1, sizeof(*s));
  if (!s) return NULL;
  const char *dump_path = getenv("HM_KWS_STUB_DUMP");
  if (dump_path && dump_path[0] != '\0') {
    s->dump = fopen(dump_path, "wb");
  }
  return s;
}

const SherpaOnnxOnlineStream *SherpaOnnxCreateKeywordStream(
    const SherpaOnnxKeywordSpotter *spotter) {
  (void)spotter;
  return create_stream();
}

const SherpaOnnxOnlineStream *SherpaOnnxCreateKeywordStreamWithKeywords(
    const SherpaOnnxKeywordSpotter *spotter, const char *keywords) {
  (void)spotter;
  (void)keywords;
  return create_stream();
}

void SherpaOnnxDestroyOnlineStream(const SherpaOnnxOnlineStream *stream) {
  if (!stream) return;
  struct SherpaOnnxOnlineStream *s = (struct SherpaOnnxOnlineStream *)stream;
  if (s->dump) fclose(s->dump);
  free(s);
}

void SherpaOnnxOnlineStreamAcceptWaveform(const SherpaOnnxOnlineStream *stream,
                                          int32_t sample_rate,
                                          const float *samples, int32_t n) {
  (void)sample_rate;
  if (!stream || !samples || n <= 0) return;
  if (stream->dump) {
    fwrite(samples, sizeof(float), (size_t)n, stream->dump);
  }
}

void SherpaOnnxOnlineStreamInputFinished(const SherpaOnnxOnlineStream *stream) {
  (void)stream;
}

int32_t SherpaOnnxIsKeywordStreamReady(const SherpaOnnxKeywordSpotter *spotter,
                                       const SherpaOnnxOnlineStream *stream) {
  (void)spotter;
  (void)stream;
  return 0;
}

void SherpaOnnxDecodeKeywordStream(const SherpaOnnxKeywordSpotter *spotter,
                                   const SherpaOnnxOnlineStream *stream) {
  (void)spotter;
  (void)stream;
}

const SherpaOnnxKeywordResult *SherpaOnnxGetKeywordResult(
    const SherpaOnnxKeywordSpotter *spotter,
    const SherpaOnnxOnlineStream *stream) {
  (void)spotter;
  (void)stream;
  SherpaOnnxKeywordResult *r =
      (SherpaOnnxKeywordResult *)calloc(1, sizeof(*r));
  if (r) r->keyword = "";
  return r;
}

void SherpaOnnxDestroyKeywordResult(const SherpaOnnxKeywordResult *r) {
  free((void *)r);
}

void SherpaOnnxResetKeywordStream(const SherpaOnnxKeywordSpotter *spotter,
                                  const SherpaOnnxOnlineStream *stream) {
  (void)spotter;
  (void)stream;
}

const SherpaOnnxVoiceActivityDetector *SherpaOnnxCreateVoiceActivityDetector(
    const SherpaOnnxVadModelConfig *config, float buffer_size_in_seconds) {
  (void)config;
  (void)buffer_size_in_seconds;
  struct SherpaOnnxVoiceActivityDetector *v =
      (struct SherpaOnnxVoiceActivityDetector *)calloc(1, sizeof(*v));
  if (!v) return NULL;
  v->rms_thr = 0.001f;
  const char *env = getenv("HM_KWS_STUB_VAD_RMS");
  if (env && env[0] != '\0') {
    float t = strtof(env, NULL);
    if (t > 0.0f) v->rms_thr = t;
  }
  return v;
}

void SherpaOnnxDestroyVoiceActivityDetector(
    const SherpaOnnxVoiceActivityDetector *p) {
  free((void *)p);
}

void SherpaOnnxVoiceActivityDetectorAcceptWaveform(
    const SherpaOnnxVoiceActivityDetector *p, const float *samples, int32_t n) {
  if (!p || !samples || n <= 0) return;
  struct SherpaOnnxVoiceActivityDetector *v =
      (struct SherpaOnnxVoiceActivityDetector *)p;
  double sq = 0.0;
  for (int32_t i = 0; i < n; i++) {
    sq += (double)samples[i] * (double)samples[i];
  }
  float rms = sqrtf((float)(sq / (double)n));
  v->detected = rms >= v->rms_thr ? 1 : 0;
}

int32_t SherpaOnnxVoiceActivityDetectorDetected(
    const SherpaOnnxVoiceActivityDetector *p) {
  return p ? p->detected : 0;
}

int32_t SherpaOnnxVoiceActivityDetectorEmpty(
    const SherpaOnnxVoiceActivityDetector *p) {
  (void)p;
  return 1;
}

void SherpaOnnxVoiceActivityDetectorFlush(
    const SherpaOnnxVoiceActivityDetector *p) {
  (void)p;
}

void SherpaOnnxVoiceActivityDetectorPop(
    const SherpaOnnxVoiceActivityDetector *p) {
  (void)p;
}
