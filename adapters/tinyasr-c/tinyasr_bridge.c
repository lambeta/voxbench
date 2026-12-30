/* tinyasr_bridge — subprocess bridge between the Apache-2.0 voxbench core and
 * the GPL-3.0 TinyASR library. voxbench NEVER links TinyASR; this standalone
 * binary is spawned per engine and talks to the core over stdio:
 *
 *   stdout (once at startup): {"ready":true,"load_ms":<ms>,"models":<n>}
 *   stdin  (one per utterance): <lang>\t<mode>\t<wav_path>\n   mode: offline|stream|both
 *   stdout (one per utterance): {"offline":{...},"stream":{...}}  or  {"error":"..."}
 *
 * TinyASR's own JSON arrays are embedded into the output raw (they are already
 * valid JSON); only text/error strings produced by THIS file are escaped.
 * Diagnostics go to stderr only — stdout must stay line-delimited JSON.
 *
 * This file is part of the voxbench repository but is licensed GPL-3.0
 * (see LICENSE in this directory) because it is a derivative work of the
 * TinyASR C API usage. It is a separate component communicating with the
 * Apache-2.0 core over pipes, which keeps the core free of GPL code.
 */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <stdint.h>
#include <stdarg.h>
#include <time.h>
#include <ctype.h>
#include "tinyasr.h"

/* ---------- timing ---------- */

static double now_sec(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return ts.tv_sec + ts.tv_nsec * 1e-9;
}

/* ---------- growable string buffer ---------- */

typedef struct {
    char *data;
    size_t len, cap;
} Buf;

static void buf_init(Buf *b) {
    b->cap = 1024;
    b->len = 0;
    b->data = malloc(b->cap);
    b->data[0] = 0;
}

static void buf_free(Buf *b) {
    free(b->data);
    b->data = NULL;
    b->len = b->cap = 0;
}

static void buf_reserve(Buf *b, size_t extra) {
    if (b->len + extra + 1 <= b->cap) return;
    while (b->len + extra + 1 > b->cap) b->cap *= 2;
    b->data = realloc(b->data, b->cap);
}

static void buf_putn(Buf *b, const char *s, size_t n) {
    buf_reserve(b, n);
    memcpy(b->data + b->len, s, n);
    b->len += n;
    b->data[b->len] = 0;
}

static void buf_puts(Buf *b, const char *s) { buf_putn(b, s, strlen(s)); }

/* Format append: size the result first (vsnprintf(NULL,0)) so nothing is
 * ever truncated, then append the full string. */
static void buf_putf(Buf *b, const char *fmt, ...) {
    va_list ap, ap2;
    va_start(ap, fmt);
    va_copy(ap2, ap);
    int n = vsnprintf(NULL, 0, fmt, ap2);
    va_end(ap2);
    if (n <= 0) {
        va_end(ap);
        return;
    }
    buf_reserve(b, (size_t)n);
    vsnprintf(b->data + b->len, (size_t)n + 1, fmt, ap);
    va_end(ap);
    b->len += (size_t)n;
}

/* Escape a C string into a JSON string literal (with the quotes). */
static void buf_put_json_str(Buf *b, const char *s) {
    buf_puts(b, "\"");
    for (const unsigned char *p = (const unsigned char *)s; *p; p++) {
        switch (*p) {
            case '"': buf_puts(b, "\\\""); break;
            case '\\': buf_puts(b, "\\\\"); break;
            case '\n': buf_puts(b, "\\n"); break;
            case '\r': buf_puts(b, "\\r"); break;
            case '\t': buf_puts(b, "\\t"); break;
            default:
                if (*p < 0x20) {
                    buf_putf(b, "\\u%04x", *p);
                } else {
                    buf_putn(b, (const char *)p, 1);
                }
        }
    }
    buf_puts(b, "\"");
}

/* ---------- word list (for rebuilding stream text) ---------- */

typedef struct {
    char *text;
    int join;
} Word;

typedef struct {
    Word *w;
    size_t n, cap;
} WordList;

static void wl_init(WordList *l) { l->w = NULL; l->n = l->cap = 0; }
static void wl_clear(WordList *l) {
    for (size_t i = 0; i < l->n; i++) free(l->w[i].text);
    l->n = 0;
}
static void wl_free(WordList *l) { wl_clear(l); free(l->w); l->w = NULL; l->cap = 0; }

static void wl_push(WordList *l, const char *text, size_t text_len, int join) {
    if (l->n == l->cap) {
        l->cap = l->cap ? l->cap * 2 : 64;
        l->w = realloc(l->w, l->cap * sizeof(Word));
    }
    l->w[l->n].text = malloc(text_len + 1);
    memcpy(l->w[l->n].text, text, text_len);
    l->w[l->n].text[text_len] = 0;
    l->w[l->n].join = join;
    l->n++;
}

static int is_cjk(unsigned int c) { return c > 0x2E80; }

/* Deterministic word concatenation, mirroring voxbench's Rust concat_words. */
static void wl_join_into(const WordList *l, Buf *out) {
    for (size_t i = 0; i < l->n; i++) {
        const char *t = l->w[i].text;
        /* whitespace-only word: paragraph/line break marker */
        int only_ws = 1, has_nl = 0;
        for (const char *p = t; *p; p++) {
            if (*p == '\n') has_nl = 1;
            if (!isspace((unsigned char)*p)) only_ws = 0;
        }
        if (only_ws) {
            if (has_nl && !(out->len > 0 && out->data[out->len - 1] == '\n')) buf_puts(out, "\n\n");
            continue;
        }
        if (out->len == 0 || out->data[out->len - 1] == '\n') {
            buf_puts(out, t);
            continue;
        }
        if (l->w[i].join) {
            buf_puts(out, t);
            continue;
        }
        unsigned char prev = (unsigned char)out->data[out->len - 1];
        unsigned char first = (unsigned char)t[0];
        int starts_punct = strchr(",.!?;:'", first) != NULL;
        int starts_cjk = is_cjk(first);
        int prev_cjk = is_cjk(prev);
        if (prev == ' ' || starts_punct || starts_cjk || prev_cjk) {
            buf_puts(out, t);
        } else {
            buf_puts(out, " ");
            buf_puts(out, t);
        }
    }
}

/* ---------- tiny JSON field scanner (tinyasr word objects only) ---------- */

/* Find the first occurrence of `key` (e.g. "\"text\":") in s at/after pos. */
static const char *find_key(const char *s, const char *key, const char *from) {
    const char *p = from ? from : s;
    size_t klen = strlen(key);
    while ((p = strstr(p, key)) != NULL) {
        if (p[klen] == 0) return NULL;
        /* value must follow immediately (":") — key already includes the quote+colon form */
        return p;
    }
    return NULL;
}

/* Extract a "text":"..." value starting at the match of `"text":`; returns
 * malloc'd unescaped string (only \" \\ \n \t \r escapes are produced by
 * tinyasr) or NULL. Advances *cursor past the value. */
static char *extract_text_value(const char *p, const char **cursor) {
    const char *colon = strchr(p, ':');
    if (!colon) return NULL;
    const char *q = colon + 1;
    while (*q == ' ' || *q == '\t') q++;
    if (*q != '"') return NULL;
    q++;
    Buf b;
    buf_init(&b);
    while (*q && *q != '"') {
        if (*q == '\\' && q[1]) {
            switch (q[1]) {
                case 'n': buf_putn(&b, "\n", 1); break;
                case 't': buf_putn(&b, "\t", 1); break;
                case 'r': buf_putn(&b, "\r", 1); break;
                default: buf_putn(&b, q + 1, 1); break;
            }
            q += 2;
        } else {
            buf_putn(&b, q, 1);
            q++;
        }
    }
    if (*q == '"') q++;
    if (cursor) *cursor = q;
    return b.data;
}

/* Append words from a tinyasr word-array JSON fragment (`[{"text":...},...]`)
 * to the word list. Tiny words are appended in order of appearance. */
static void wl_push_from_words_json(WordList *l, const char *json) {
    const char *p = json;
    while ((p = find_key(p, "\"text\"", p)) != NULL) {
        const char *after;
        char *text = extract_text_value(p, &after);
        if (!text) break;
        int join = 0;
        /* look for "join":true before the next "text" key */
        const char *next_text = find_key(after, "\"text\"", after);
        const char *j = find_key(after, "\"join\"", after);
        if (j && (!next_text || j < next_text)) {
            const char *colon = strchr(j, ':');
            if (colon && (colon[1] == 't' || (colon[1] == ' ' && strchr(colon, 't')))) join = 1;
        }
        wl_push(l, text, strlen(text), join);
        free(text);
        p = after;
    }
}

/* ---------- WAV reading (RIFF chunk walker) ---------- */

static float *read_wav(const char *path, size_t *n_out) {
    FILE *fp = fopen(path, "rb");
    if (!fp) { fprintf(stderr, "bridge: cannot open %s\n", path); return NULL; }
    uint8_t hdr[12];
    if (fread(hdr, 1, 12, fp) != 12 || memcmp(hdr, "RIFF", 4) || memcmp(hdr + 8, "WAVE", 4)) {
        fprintf(stderr, "bridge: not a RIFF/WAVE file\n"); fclose(fp); return NULL;
    }
    int fmt_seen = 0, channels = 0, bits = 0, rate = 0;
    long data_pos = -1;
    uint32_t data_len = 0;
    uint8_t chunk[8];
    while (fread(chunk, 1, 8, fp) == 8) {
        uint32_t sz = (uint32_t)chunk[4] | (uint32_t)chunk[5] << 8 | (uint32_t)chunk[6] << 16 | (uint32_t)chunk[7] << 24;
        if (!memcmp(chunk, "fmt ", 4)) {
            uint8_t f[16];
            if (fread(f, 1, sz < 16 ? sz : 16, fp) != (sz < 16 ? sz : 16)) break;
            int format = f[0] | f[1] << 8;
            channels = f[2] | f[3] << 8;
            rate = f[4] | f[5] << 8 | f[6] << 16 | (int)f[7] << 24;
            bits = f[14] | f[15] << 8;
            fmt_seen = (format == 1);
            if (sz > 16) fseek(fp, sz - 16, SEEK_CUR);
        } else if (!memcmp(chunk, "data", 4)) {
            data_pos = ftell(fp);
            data_len = sz;
            fseek(fp, sz + (sz & 1), SEEK_CUR);
        } else {
            fseek(fp, sz + (sz & 1), SEEK_CUR);
        }
        if (fmt_seen && data_pos >= 0) break;
    }
    if (!fmt_seen || data_pos < 0 || channels != 1 || bits != 16 || rate != 16000) {
        fprintf(stderr, "bridge: need 16 kHz mono 16-bit PCM (got ch=%d bits=%d rate=%d)\n", channels, bits, rate);
        fclose(fp);
        return NULL;
    }
    fseek(fp, data_pos, SEEK_SET);
    size_t n = data_len / 2;
    int16_t *raw = malloc(n * 2 ? n * 2 : 1);
    if (n > 0 && fread(raw, 2, n, fp) != n) { fprintf(stderr, "bridge: short read\n"); fclose(fp); free(raw); return NULL; }
    fclose(fp);
    float *pcm = malloc((n ? n : 1) * sizeof(float));
    for (size_t i = 0; i < n; i++) pcm[i] = raw[i] / 32768.0f;
    free(raw);
    *n_out = n;
    return pcm;
}

/* ---------- model/lang lookup ---------- */

typedef struct {
    tinyasr_models *m;
} ModelEntry;

static ModelEntry *g_models = NULL;
static size_t g_n_models = 0;

/* exact (case-insensitive) tinyasr_lang match, then prefix before '-' match */
static tinyasr_models *find_model_for_lang(const char *lang, const char **matched) {
    for (size_t i = 0; i < g_n_models; i++) {
        tinyasr_models *m = g_models[i].m;
        for (uint32_t k = 0; k < tinyasr_lang_count(m); k++) {
            if (strcasecmp(tinyasr_lang(m, k), lang) == 0) {
                if (matched) *matched = tinyasr_lang(m, k);
                return m;
            }
        }
    }
    for (size_t i = 0; i < g_n_models; i++) {
        tinyasr_models *m = g_models[i].m;
        for (uint32_t k = 0; k < tinyasr_lang_count(m); k++) {
            const char *ml = tinyasr_lang(m, k);
            const char *dash_l = strchr(lang, '-');
            const char *dash_m = strchr(ml, '-');
            size_t len_l = dash_l ? (size_t)(dash_l - lang) : strlen(lang);
            size_t len_m = dash_m ? (size_t)(dash_m - ml) : strlen(ml);
            if (len_l == len_m && strncasecmp(ml, lang, len_l) == 0) {
                if (matched) *matched = ml;
                return m;
            }
        }
    }
    return NULL;
}

/* ---------- offline file pass ---------- */

static int run_offline(tinyasr_models *m, const char *lang, const float *pcm, size_t n,
                       Buf *text_out, double *decode_seconds) {
    char err[512];
    tinyasr_file *f = tinyasr_file_new(m, lang, 0, err, sizeof err);
    if (!f) {
        fprintf(stderr, "bridge: tinyasr_file_new: %s\n", err);
        return -1;
    }
    size_t chunk = (size_t)tinyasr_chunk_ms(m) * 16;
    WordList words;
    wl_init(&words);
    double t0 = now_sec();
    int first = 1;
    for (size_t off = 0; off < n; off += chunk) {
        size_t c = n - off < chunk ? n - off : chunk;
        if (first) { t0 = now_sec(); first = 0; }
        tinyasr_file_push(f, pcm + off, c);
        const char *piece;
        while ((piece = tinyasr_file_next(f))) wl_push_from_words_json(&words, piece);
    }
    tinyasr_file_finish(f);
    const char *piece;
    while ((piece = tinyasr_file_next(f))) wl_push_from_words_json(&words, piece);
    *decode_seconds = now_sec() - t0;
    wl_join_into(&words, text_out);
    wl_free(&words);
    tinyasr_file_free(f);
    return 0;
}

/* ---------- streaming session pass ---------- */

typedef struct {
    double t_audio;
    char *json; /* owned copy of the raw event array */
} PushEvent;

typedef struct {
    PushEvent *e;
    size_t n, cap;
} EventLog;

static void el_init(EventLog *l) { l->e = NULL; l->n = l->cap = 0; }
static void el_free(EventLog *l) {
    for (size_t i = 0; i < l->n; i++) free(l->e[i].json);
    free(l->e);
}
static void el_push(EventLog *l, double t_audio, const char *json) {
    if (l->n == l->cap) {
        l->cap = l->cap ? l->cap * 2 : 64;
        l->e = realloc(l->e, l->cap * sizeof(PushEvent));
    }
    l->e[l->n].t_audio = t_audio;
    l->e[l->n].json = strdup(json ? json : "[]");
    l->n++;
}

/* forward: append commit/replace words from a raw event array to `committed` */
static void absorb_session_events(const char *json, WordList *committed, int *saw_replace);

static int run_stream(tinyasr_models *m, const char *lang, const float *pcm, size_t n,
                      Buf *text_out, double *decode_seconds, EventLog *log) {
    char err[512];
    tinyasr_session *s = tinyasr_session_new(m, lang, NULL, 0, 0, err, sizeof err);
    if (!s) {
        fprintf(stderr, "bridge: tinyasr_session_new: %s\n", err);
        return -1;
    }
    size_t chunk = (size_t)tinyasr_chunk_ms(m) * 16;
    size_t pushed = 0;
    double decode = 0.0;
    WordList committed;
    wl_init(&committed);
    while (pushed < n) {
        size_t c = n - pushed < chunk ? n - pushed : chunk;
        double t0 = now_sec();
        const char *ev = tinyasr_session_push(s, pcm + pushed, c);
        decode += now_sec() - t0;
        pushed += c;
        double t_audio = pushed / 16000.0;
        el_push(log, t_audio, ev);
        /* session strings are invalidated by the next call: absorb now */
        absorb_session_events(ev, &committed, NULL);
    }
    double t0 = now_sec();
    const char *ev = tinyasr_session_finish(s);
    decode += now_sec() - t0;
    el_push(log, n / 16000.0, ev);
    absorb_session_events(ev, &committed, NULL);
    *decode_seconds = decode;
    wl_join_into(&committed, text_out);
    wl_free(&committed);
    tinyasr_session_free(s);
    return 0;
}

/* Walk one raw session event array; on each commit append words, on each
 * replace swap the whole list. Detects event kind by scanning for the
 * "type":"..." field at each object start. */
static void absorb_session_events(const char *json, WordList *committed, int *saw_replace) {
    (void)saw_replace;
    const char *p = json;
    while ((p = strchr(p, '{')) != NULL) {
        const char *type_key = find_key(p, "\"type\"", p);
        if (!type_key) break;
        /* type value must belong to this object (before the next '}') */
        const char *obj_end = strchr(p, '}');
        if (!obj_end || type_key > obj_end) { p++; continue; }
        const char *colon = strchr(type_key, ':');
        if (!colon || colon > obj_end) { p++; continue; }
        const char *q = colon + 1;
        while (*q == ' ') q++;
        if (*q != '"') { p++; continue; }
        q++;
        char type[16] = {0};
        size_t ti = 0;
        while (*q && *q != '"' && ti < sizeof type - 1) type[ti++] = *q++;
        const char *words_key = find_key(p, "\"words\"", p);
        if (strcmp(type, "commit") == 0) {
            if (words_key && words_key < obj_end) wl_push_from_words_json(committed, words_key);
        } else if (strcmp(type, "replace") == 0) {
            if (words_key && words_key < obj_end) {
                WordList fresh;
                wl_init(&fresh);
                wl_push_from_words_json(&fresh, words_key);
                wl_clear(committed);
                for (size_t i = 0; i < fresh.n; i++) {
                    wl_push(committed, fresh.w[i].text, strlen(fresh.w[i].text), fresh.w[i].join);
                }
                wl_free(&fresh);
            }
        }
        p = obj_end ? obj_end : p + 1;
    }
}

/* ---------- main loop ---------- */

static void print_ready(double load_ms) {
    printf("{\"ready\":true,\"load_ms\":%.1f,\"models\":%zu}\n", load_ms, g_n_models);
    fflush(stdout);
}

static void print_error(const char *msg) {
    Buf b;
    buf_init(&b);
    buf_puts(&b, "{\"error\":");
    buf_put_json_str(&b, msg);
    buf_puts(&b, "}");
    printf("%s\n", b.data);
    fflush(stdout);
    buf_free(&b);
}

int main(int argc, char **argv) {
    const char *vad_path = NULL;
    const char *para_path = NULL;
    uint32_t threads = 4;
    const char **model_paths = malloc(sizeof(char *) * (size_t)(argc + 1));
    size_t n_model_paths = 0;

    for (int i = 1; i < argc; i++) {
        if (strcmp(argv[i], "--model") == 0 && i + 1 < argc) {
            model_paths[n_model_paths++] = argv[++i];
        } else if (strcmp(argv[i], "--vad") == 0 && i + 1 < argc) {
            vad_path = argv[++i];
        } else if (strcmp(argv[i], "--para") == 0 && i + 1 < argc) {
            para_path = argv[++i];
        } else if (strcmp(argv[i], "--threads") == 0 && i + 1 < argc) {
            threads = (uint32_t)atoi(argv[++i]);
        } else {
            fprintf(stderr, "bridge: unknown argument %s\n", argv[i]);
            fprintf(stderr, "usage: %s --model m.tzf [--model m2.tzf] --vad v.onnx [--para p.tpar] [--threads N]\n", argv[0]);
            free(model_paths);
            return 2;
        }
    }
    if (n_model_paths == 0 || !vad_path) {
        fprintf(stderr, "bridge: need at least one --model and --vad\n");
        free(model_paths);
        return 2;
    }

    char err[512];
    double t0 = now_sec();
    g_models = malloc(sizeof(ModelEntry) * n_model_paths);
    for (size_t i = 0; i < n_model_paths; i++) {
        tinyasr_models *m = tinyasr_load_file(model_paths[i], vad_path, err, sizeof err);
        if (!m) {
            fprintf(stderr, "bridge: tinyasr_load_file(%s): %s\n", model_paths[i], err);
            print_error(err);
            free(model_paths);
            return 1;
        }
        tinyasr_set_threads(m, threads);
        g_models[g_n_models++].m = m;
    }
    if (para_path) {
        for (size_t i = 0; i < g_n_models; i++) {
            if (tinyasr_set_para_file(g_models[i].m, para_path, err, sizeof err) != 1)
                fprintf(stderr, "bridge: tinypar disabled for model %zu: %s\n", i, err);
        }
    }
    double load_ms = (now_sec() - t0) * 1000.0;
    print_ready(load_ms);
    free(model_paths);

    /* command loop: <lang>\t<mode>\t<wav_path>\n */
    char line[4096];
    while (fgets(line, sizeof line, stdin)) {
        char *nl = strchr(line, '\n');
        if (nl) *nl = 0;
        if (line[0] == 0) continue;
        char *lang = line;
        char *mode = strchr(lang, '\t');
        if (!mode) { print_error("bad command line (want lang\\tmode\\twav)"); continue; }
        *mode++ = 0;
        char *wav = strchr(mode, '\t');
        if (!wav) { print_error("bad command line (want lang\\tmode\\twav)"); continue; }
        *wav++ = 0;
        int want_offline = strcmp(mode, "offline") == 0 || strcmp(mode, "both") == 0;
        int want_stream = strcmp(mode, "stream") == 0 || strcmp(mode, "both") == 0;
        if (!want_offline && !want_stream) { print_error("unknown mode (want offline|stream|both)"); continue; }

        const char *matched = NULL;
        tinyasr_models *m = find_model_for_lang(lang, &matched);
        if (!m) {
            print_error("no loaded model supports the requested language");
            continue;
        }
        size_t n = 0;
        float *pcm = read_wav(wav, &n);
        if (!pcm) { print_error("cannot read/parse WAV (need 16 kHz mono 16-bit PCM)"); continue; }
        double audio_seconds = n / 16000.0;

        Buf text;
        buf_init(&text);
        double decode_seconds = 0.0;
        int rc = 0;
        EventLog log;
        el_init(&log);

        /* offline pass */
        if (want_offline) {
            rc = run_offline(m, matched, pcm, n, &text, &decode_seconds);
        }
        if (rc != 0) {
            print_error("offline pass failed (see stderr)");
            free(pcm);
            buf_free(&text);
            el_free(&log);
            continue;
        }
        Buf offline_text = text;
        buf_init(&text);

        /* stream pass */
        double stream_decode = 0.0;
        if (want_stream) {
            rc = run_stream(m, matched, pcm, n, &text, &stream_decode, &log);
        }
        if (rc != 0) {
            print_error("stream pass failed (see stderr)");
            free(pcm);
            buf_free(&text);
            buf_free(&offline_text);
            el_free(&log);
            continue;
        }

        /* one JSON result line */
        Buf out;
        buf_init(&out);
        buf_puts(&out, "{");
        if (want_offline) {
            buf_puts(&out, "\"offline\":{\"text\":");
            buf_put_json_str(&out, offline_text.data);
            buf_putf(&out, ",\"decode_seconds\":%.4f,\"audio_seconds\":%.4f}", decode_seconds, audio_seconds);
            if (want_stream) buf_puts(&out, ",");
        }
        if (want_stream) {
            buf_puts(&out, "\"stream\":{\"text\":");
            buf_put_json_str(&out, text.data);
            buf_putf(&out, ",\"decode_seconds\":%.4f,\"audio_seconds\":%.4f,\"events\":[", stream_decode, audio_seconds);
            for (size_t i = 0; i < log.n; i++) {
                if (i) buf_puts(&out, ",");
                buf_putf(&out, "{\"t_audio\":%.4f,\"events\":%s}", log.e[i].t_audio, log.e[i].json);
            }
            buf_puts(&out, "]}");
        }
        buf_puts(&out, "}");
        printf("%s\n", out.data);
        fflush(stdout);

        buf_free(&out);
        buf_free(&text);
        buf_free(&offline_text);
        el_free(&log);
        free(pcm);
    }

    for (size_t i = 0; i < g_n_models; i++) tinyasr_free(g_models[i].m);
    free(g_models);
    return 0;
}
