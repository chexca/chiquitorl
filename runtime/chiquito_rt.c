#if !defined(_WIN32) && !defined(_POSIX_C_SOURCE)
#define _POSIX_C_SOURCE 200809L
#endif

#include "chiquito_rt.h"

#include <errno.h>
#include <inttypes.h>
#include <limits.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#endif

typedef struct {
    jmp_buf env;
    CqtArenaMark arena_mark;
} CqtTryFrame;

static CqtTryFrame cqt_try_stack[CQT_TRY_MAX_DEPTH];
static int cqt_try_depth = 0;
static CqtStr cqt_last_error = { NULL, 0 };
static int cqt_argc = 0;
static char **cqt_argv = NULL;

#define CQT_ARENA_DEFAULT_CAP ((size_t)262144u)

CqtArenaChunk *cqt_arena_current = NULL;
static CqtArenaChunk *cqt_arena_spare = NULL;

static void *cqt_xmalloc(size_t size) {
    void *ptr = malloc(size > 0 ? size : 1);
    if (!ptr) {
        fprintf(stderr, "¡NO PUEDOR! Memoria agotada en tiempo de ejecución (malloc %zu bytes).\n", size);
        exit(1);
    }
    return ptr;
}

static void *cqt_xrealloc(void *ptr, size_t size) {
    void *new_ptr = realloc(ptr, size > 0 ? size : 1);
    if (!new_ptr) {
        fprintf(stderr, "¡NO PUEDOR! Memoria agotada en tiempo de ejecución (realloc %zu bytes).\n", size);
        exit(1);
    }
    return new_ptr;
}

static CqtStr cqt_str_from_buf(const char *s, size_t len) {
    CqtStr out;
    char *buf = (char *)cqt_xmalloc(len + 1);
    if (len > 0 && s != NULL) {
        memcpy(buf, s, len);
    }
    buf[len] = '\0';
    out.data = buf;
    out.len = len;
    return out;
}

static CqtStr cqt_str_arena_from_buf(const char *s, size_t len) {
    CqtStr out;
    char *buf = (char *)cqt_arena_alloc(len + 1);
    if (len > 0 && s != NULL) {
        memcpy(buf, s, len);
    }
    buf[len] = '\0';
    out.data = buf;
    out.len = len;
    return out;
}

static CqtArenaChunk *cqt_arena_new_chunk(size_t min_cap) {
    size_t cap = min_cap > CQT_ARENA_DEFAULT_CAP ? min_cap : CQT_ARENA_DEFAULT_CAP;
    if (cap == CQT_ARENA_DEFAULT_CAP && cqt_arena_spare != NULL) {
        CqtArenaChunk *chunk = cqt_arena_spare;
        cqt_arena_spare = NULL;
        chunk->prev = NULL;
        chunk->used = 0;
        return chunk;
    }
    if (cap > SIZE_MAX - sizeof(CqtArenaChunk)) {
        fprintf(stderr, "¡NO PUEDOR! Desbordamiento de tamaño en arena.\n");
        exit(1);
    }
    CqtArenaChunk *chunk = (CqtArenaChunk *)cqt_xmalloc(sizeof(CqtArenaChunk) + cap);
    chunk->prev = NULL;
    chunk->used = 0;
    chunk->cap = cap;
    return chunk;
}

static void cqt_arena_release_chunk(CqtArenaChunk *chunk) {
    if (chunk == NULL) {
        return;
    }
    if (chunk->cap == CQT_ARENA_DEFAULT_CAP && cqt_arena_spare == NULL) {
        chunk->prev = NULL;
        chunk->used = 0;
        cqt_arena_spare = chunk;
        return;
    }
    free(chunk);
}

static bool cqt_ptr_in_range(const void *ptr, const uint8_t *start, const uint8_t *end) {
    uintptr_t p = (uintptr_t)ptr;
    return p >= (uintptr_t)start && p < (uintptr_t)end;
}

void *cqt_arena_alloc_slow(size_t size) {
    if (size > SIZE_MAX - 7u) {
        fprintf(stderr, "¡NO PUEDOR! Desbordamiento de tamaño en arena.\n");
        exit(1);
    }
    size_t aligned = (size + 7u) & ~(size_t)7u;
    if (cqt_arena_current != NULL && aligned <= cqt_arena_current->cap - cqt_arena_current->used) {
        void *ptr = cqt_arena_current->data + cqt_arena_current->used;
        cqt_arena_current->used += aligned;
        return ptr;
    }
    CqtArenaChunk *chunk = cqt_arena_new_chunk(aligned);
    chunk->prev = cqt_arena_current;
    cqt_arena_current = chunk;
    void *ptr = chunk->data;
    chunk->used = aligned;
    return ptr;
}

CqtArenaMark cqt_arena_mark_slow(void) {
    if (cqt_arena_current == NULL) {
        cqt_arena_current = cqt_arena_new_chunk(CQT_ARENA_DEFAULT_CAP);
    }
    CqtArenaMark m;
    m.chunk = cqt_arena_current;
    m.used = cqt_arena_current->used;
    return m;
}

void cqt_arena_reset_slow(CqtArenaMark mark) {
    CqtArenaChunk *cur = cqt_arena_current;
    while (cur != NULL && cur != mark.chunk) {
        CqtArenaChunk *prev = cur->prev;
        cqt_arena_release_chunk(cur);
        cur = prev;
    }
    cqt_arena_current = cur;
    if (cur != NULL) {
        cur->used = mark.used;
    }
}

CqtStr cqt_arena_reset_keep_str(CqtArenaMark mark, CqtStr s) {
    if (s.data == NULL) {
        cqt_arena_reset(mark);
        return s;
    }

    if (mark.chunk != NULL &&
        cqt_ptr_in_range(s.data, mark.chunk->data + mark.used, mark.chunk->data + mark.chunk->used)) {
        if (s.len <= SIZE_MAX - 8u) {
            size_t aligned = ((s.len + 1u) + 7u) & ~(size_t)7u;
            if (aligned <= mark.chunk->cap - mark.used) {
                uint8_t *dst = mark.chunk->data + mark.used;
                if (s.len > 0) {
                    memmove(dst, s.data, s.len);
                }
                dst[s.len] = '\0';
                cqt_arena_reset(mark);
                mark.chunk->used = mark.used + aligned;
                CqtStr out;
                out.data = (char *)dst;
                out.len = s.len;
                return out;
            }
        }
    } else {
        bool in_newer_chunk = false;
        for (CqtArenaChunk *c = cqt_arena_current; c != NULL && c != mark.chunk; c = c->prev) {
            if (cqt_ptr_in_range(s.data, c->data, c->data + c->used)) {
                in_newer_chunk = true;
                break;
            }
        }
        if (!in_newer_chunk) {
            cqt_arena_reset(mark);
            return s;
        }
    }

    if (s.len > SIZE_MAX - 8u) {
        fprintf(stderr, "¡NO PUEDOR! Cadena demasiado grande para promover de arena.\n");
        exit(1);
    }
    char stack_buf[256];
    char *tmp = (s.len < sizeof(stack_buf)) ? stack_buf : (char *)cqt_xmalloc(s.len + 1u);
    if (s.len > 0) {
        memcpy(tmp, s.data, s.len);
    }
    tmp[s.len] = '\0';

    cqt_arena_reset(mark);

    char *dst = (char *)cqt_arena_alloc(s.len + 1u);
    if (s.len > 0) {
        memcpy(dst, tmp, s.len);
    }
    dst[s.len] = '\0';
    if (tmp != stack_buf) {
        free(tmp);
    }

    CqtStr out;
    out.data = dst;
    out.len = s.len;
    return out;
}

static bool cqt_arena_ptr_in_freed_zone(CqtArenaMark mark, const void *ptr) {
    if (ptr == NULL) {
        return false;
    }
    if (mark.chunk != NULL &&
        cqt_ptr_in_range(ptr, mark.chunk->data + mark.used, mark.chunk->data + mark.chunk->used)) {
        return true;
    }
    for (CqtArenaChunk *c = cqt_arena_current; c != NULL && c != mark.chunk; c = c->prev) {
        if (cqt_ptr_in_range(ptr, c->data, c->data + c->used)) {
            return true;
        }
    }
    return false;
}

void cqt_arena_compact_strs_slow(CqtArenaMark mark, CqtStr **live_ptrs, size_t count) {
    if (count == 0 || live_ptrs == NULL) {
        cqt_arena_reset(mark);
        return;
    }

    char *stack_tmps[32];
    char **tmps = stack_tmps;
    if (count > 32u) {
        if (count > SIZE_MAX / sizeof(char *)) {
            fprintf(stderr, "¡NO PUEDOR! Demasiadas cadenas vivas al compactar arena.\n");
            exit(1);
        }
        tmps = (char **)cqt_xmalloc(count * sizeof(char *));
    }

    for (size_t i = 0; i < count; i++) {
        tmps[i] = NULL;
        if (live_ptrs[i] == NULL) {
            continue;
        }
        CqtStr s = *live_ptrs[i];
        if (s.data != NULL && cqt_arena_ptr_in_freed_zone(mark, s.data)) {
            if (s.len > SIZE_MAX - 8u) {
                fprintf(stderr, "¡NO PUEDOR! Cadena demasiado grande para compactar arena.\n");
                exit(1);
            }
            char *tmp = (char *)cqt_xmalloc(s.len + 1u);
            if (s.len > 0) {
                memcpy(tmp, s.data, s.len);
            }
            tmp[s.len] = '\0';
            tmps[i] = tmp;
        }
    }

    cqt_arena_reset(mark);

    for (size_t i = 0; i < count; i++) {
        if (tmps[i] == NULL) {
            continue;
        }
        size_t len = live_ptrs[i]->len;
        char *dst = (char *)cqt_arena_alloc(len + 1u);
        if (len > 0) {
            memcpy(dst, tmps[i], len);
        }
        dst[len] = '\0';
        live_ptrs[i]->data = dst;
        free(tmps[i]);
    }

    if (tmps != stack_tmps) {
        free(tmps);
    }
}

CqtStr cqt_str_heap_dup(CqtStr s) {
    if (s.data == NULL) {
        return cqt_str_from_buf("", 0);
    }
    return cqt_str_from_buf(s.data, s.len);
}

/* Copia una CqtStr a un buffer terminado en '\0' (usa stack si es corta). */
static char *cqt_str_to_cstr_temp(CqtStr s, char *stack_buf, size_t stack_size, bool *out_heap) {
    if (s.len < stack_size) {
        if (s.len > 0 && s.data != NULL) {
            memcpy(stack_buf, s.data, s.len);
        }
        stack_buf[s.len] = '\0';
        *out_heap = false;
        return stack_buf;
    }
    char *heap_buf = (char *)cqt_xmalloc(s.len + 1);
    if (s.len > 0 && s.data != NULL) {
        memcpy(heap_buf, s.data, s.len);
    }
    heap_buf[s.len] = '\0';
    *out_heap = true;
    return heap_buf;
}

void cqt_rt_init(void) {
#ifdef _WIN32
    SetConsoleOutputCP(65001);
    SetConsoleCP(65001);
#endif
    if (cqt_arena_current == NULL) {
        cqt_arena_current = cqt_arena_new_chunk(CQT_ARENA_DEFAULT_CAP);
    }
}

void cqt_rt_init_args(int argc, char **argv) {
    cqt_argc = argc;
    cqt_argv = argv;
    cqt_rt_init();
}

/* Strings */

CqtStr cqt_str_concat(CqtStr a, CqtStr b) {
    if (a.len > SIZE_MAX - 8u || b.len > SIZE_MAX - 8u - a.len) {
        fprintf(stderr, "¡NO PUEDOR! Desbordamiento de tamaño al concatenar cadenas.\n");
        exit(1);
    }
    size_t total = a.len + b.len;
    char *buf = (char *)cqt_arena_alloc(total + 1u);
    if (a.len > 0 && a.data != NULL) {
        memcpy(buf, a.data, a.len);
    }
    if (b.len > 0 && b.data != NULL) {
        memcpy(buf + a.len, b.data, b.len);
    }
    buf[total] = '\0';
    CqtStr out;
    out.data = buf;
    out.len = total;
    return out;
}

bool cqt_str_eq(CqtStr a, CqtStr b) {
    if (a.len != b.len) {
        return false;
    }
    if (a.len == 0) {
        return true;
    }
    if (a.data == b.data) {
        return true;
    }
    if (a.data == NULL || b.data == NULL) {
        return false;
    }
    return memcmp(a.data, b.data, a.len) == 0;
}

int64_t cqt_str_len(CqtStr s) {
    if (s.data == NULL || s.len == 0) {
        return 0;
    }
    int64_t count = 0;
    for (size_t i = 0; i < s.len; i++) {
        unsigned char b = (unsigned char)s.data[i];
        if ((b & 0xC0u) != 0x80u) {
            count++;
        }
    }
    return count;
}

/* Conversiones */

CqtStr cqt_i64_to_str(int64_t v) {
    char tmp[24];
    char *end = tmp + sizeof(tmp);
    char *p = end;
    bool neg = (v < 0);
    uint64_t u = neg ? (uint64_t)(-(v + 1)) + 1u : (uint64_t)v;
    do {
        *--p = (char)('0' + (u % 10u));
        u /= 10u;
    } while (u != 0);
    if (neg) {
        *--p = '-';
    }
    size_t len = (size_t)(end - p);
    char *buf = (char *)cqt_arena_alloc(len + 1u);
    memcpy(buf, p, len);
    buf[len] = '\0';
    CqtStr out;
    out.data = buf;
    out.len = len;
    return out;
}

CqtStr cqt_f64_to_str(double v) {
    char buf[64];
    int n = snprintf(buf, sizeof(buf), "%.15g", v);
    if (n < 0) {
        return cqt_str_arena_from_buf("", 0);
    }
    size_t len = (size_t)n;
    if (len >= sizeof(buf)) {
        len = sizeof(buf) - 1u;
    }
    return cqt_str_arena_from_buf(buf, len);
}

CqtStr cqt_bool_to_str(bool v) {
    return cqt_str_from_lit(v ? "sirl" : "norl");
}

int64_t cqt_str_to_i64(CqtStr s, const char *file, int line, int col, const char *func) {
    if (s.data == NULL || s.len == 0) {
        cqt_throw(cqt_str_from_lit("¡Cobarderl! No puedo convertir una cadena vacía a entero."), file, line, col, func);
    }
    char stack_buf[128];
    bool is_heap = false;
    char *buf = cqt_str_to_cstr_temp(s, stack_buf, sizeof(stack_buf), &is_heap);

    errno = 0;
    char *end = NULL;
    long long val = strtoll(buf, &end, 10);
    bool valid = (errno != ERANGE) &&
                 (end != buf) &&
                 ((size_t)(end - buf) == s.len) &&
                 (val >= (long long)INT64_MIN) &&
                 (val <= (long long)INT64_MAX);

    if (is_heap) {
        free(buf);
    }

    if (!valid) {
        cqt_throw(cqt_str_from_lit("¡Cobarderl! Cadena inválida al convertir a entero, ¡no puedor!"), file, line, col, func);
    }
    return (int64_t)val;
}

double cqt_str_to_f64(CqtStr s, const char *file, int line, int col, const char *func) {
    if (s.data == NULL || s.len == 0) {
        cqt_throw(cqt_str_from_lit("¡Cobarderl! No puedo convertir una cadena vacía a flotante."), file, line, col, func);
    }
    char stack_buf[128];
    bool is_heap = false;
    char *buf = cqt_str_to_cstr_temp(s, stack_buf, sizeof(stack_buf), &is_heap);

    errno = 0;
    char *end = NULL;
    double val = strtod(buf, &end);
    bool overflow = (errno == ERANGE) && (val == HUGE_VAL || val == -HUGE_VAL);
    bool valid = !overflow &&
                 (end != buf) &&
                 ((size_t)(end - buf) == s.len);

    if (is_heap) {
        free(buf);
    }

    if (!valid) {
        cqt_throw(cqt_str_from_lit("¡Cobarderl! Cadena inválida al convertir a flotante, ¡no puedor!"), file, line, col, func);
    }
    return val;
}

/* Entrada / Salida */

void cqt_print_i64(int64_t v) {
    printf("%" PRId64 "\n", v);
}

void cqt_print_f64(double v) {
    printf("%.15g\n", v);
}

void cqt_print_bool(bool v) {
    printf("%s\n", v ? "sirl" : "norl");
}

void cqt_print_str(CqtStr s) {
    if (s.len > 0 && s.data != NULL) {
        fwrite(s.data, 1, s.len, stdout);
    }
    putchar('\n');
}

void cqt_print_list_i64(CqtListI64 *list) {
    putchar('[');
    if (list != NULL) {
        for (size_t i = 0; i < list->len; i++) {
            if (i > 0) {
                fputs(", ", stdout);
            }
            printf("%" PRId64, list->data[i]);
        }
    }
    puts("]");
}

void cqt_print_list_f64(CqtListF64 *list) {
    putchar('[');
    if (list != NULL) {
        for (size_t i = 0; i < list->len; i++) {
            if (i > 0) {
                fputs(", ", stdout);
            }
            printf("%.15g", list->data[i]);
        }
    }
    puts("]");
}

void cqt_print_list_bool(CqtListBool *list) {
    putchar('[');
    if (list != NULL) {
        for (size_t i = 0; i < list->len; i++) {
            if (i > 0) {
                fputs(", ", stdout);
            }
            fputs(list->data[i] ? "sirl" : "norl", stdout);
        }
    }
    puts("]");
}

void cqt_print_list_str(CqtListStr *list) {
    putchar('[');
    if (list != NULL) {
        for (size_t i = 0; i < list->len; i++) {
            CqtStr v = list->data[i];
            if (i > 0) {
                fputs(", ", stdout);
            }
            putchar('"');
            if (v.len > 0 && v.data != NULL) {
                fwrite(v.data, 1, v.len, stdout);
            }
            putchar('"');
        }
    }
    puts("]");
}

CqtStr cqt_read_line(void) {
    char stack_buf[256];
    char *tmp = stack_buf;
    size_t cap = sizeof(stack_buf);
    size_t len = 0;

    for (;;) {
        int ch = fgetc(stdin);
        if (ch == EOF || ch == '\n') {
            break;
        }
        if (len + 1 >= cap) {
            if (cap > SIZE_MAX / 2) {
                if (tmp != stack_buf) {
                    free(tmp);
                }
                fprintf(stderr, "¡NO PUEDOR! Línea demasiado larga en entrada estándar.\n");
                exit(1);
            }
            size_t new_cap = cap * 2;
            if (tmp == stack_buf) {
                char *heap_buf = (char *)cqt_xmalloc(new_cap);
                memcpy(heap_buf, stack_buf, len);
                tmp = heap_buf;
            } else {
                tmp = (char *)cqt_xrealloc(tmp, new_cap);
            }
            cap = new_cap;
        }
        tmp[len++] = (char)ch;
    }

    while (len > 0 && (tmp[len - 1] == '\r' || tmp[len - 1] == '\n')) {
        len--;
    }

    if (len > SIZE_MAX - 8u) {
        if (tmp != stack_buf) {
            free(tmp);
        }
        fprintf(stderr, "¡NO PUEDOR! Línea demasiado larga en entrada estándar.\n");
        exit(1);
    }
    char *buf = (char *)cqt_arena_alloc(len + 1u);
    if (len > 0) {
        memcpy(buf, tmp, len);
    }
    buf[len] = '\0';
    if (tmp != stack_buf) {
        free(tmp);
    }

    CqtStr out;
    out.data = buf;
    out.len = len;
    return out;
}

/* Listas dinámicas */

static void *cqt_list_alloc_buf(size_t elem_size, size_t initial_cap) {
    if (initial_cap > 0 && initial_cap > SIZE_MAX / elem_size) {
        fprintf(stderr, "¡NO PUEDOR! Capacidad inicial de lista demasiado grande.\n");
        exit(1);
    }
    return initial_cap > 0 ? cqt_xmalloc(elem_size * initial_cap) : NULL;
}

static void *cqt_list_grow_buf(void *data, size_t *cap, size_t elem_size) {
    size_t new_cap = *cap == 0 ? 4 : *cap * 2;
    if (new_cap < *cap || new_cap > SIZE_MAX / elem_size) {
        fprintf(stderr, "¡NO PUEDOR! Desbordamiento de capacidad en lista.\n");
        exit(1);
    }
    void *new_data = cqt_xrealloc(data, new_cap * elem_size);
    *cap = new_cap;
    return new_data;
}

CqtList *cqt_list_new(size_t elem_size, size_t initial_cap) {
    if (elem_size == 0) {
        elem_size = 1;
    }
    CqtList *list = (CqtList *)cqt_xmalloc(sizeof(CqtList));
    list->elem_size = elem_size;
    list->len = 0;
    list->cap = initial_cap;
    list->data = cqt_list_alloc_buf(elem_size, initial_cap);
    return list;
}

void cqt_list_free(CqtList *list) {
    if (list == NULL) {
        return;
    }
    free(list->data);
    free(list);
}

void cqt_list_push(CqtList *list, const void *elem) {
    if (list == NULL || elem == NULL) {
        return;
    }
    if (list->len >= list->cap) {
        list->data = cqt_list_grow_buf(list->data, &list->cap, list->elem_size);
    }
    memcpy((char *)list->data + list->len * list->elem_size, elem, list->elem_size);
    list->len++;
}

void *cqt_list_at(CqtList *list, int64_t index, const char *file, int line, int col, const char *func) {
    if (CQT_UNLIKELY(list == NULL || index < 0 || (uint64_t)index >= (uint64_t)list->len)) {
        cqt_throw_oob(index, list != NULL ? list->len : (size_t)0, file, line, col, func);
    }
    return (char *)list->data + (size_t)index * list->elem_size;
}

void cqt_list_pop(CqtList *list, void *out_elem, const char *file, int line, int col, const char *func) {
    if (CQT_UNLIKELY(list == NULL || list->len == 0)) {
        cqt_throw_empty_pop(file, line, col, func);
    }
    list->len--;
    if (out_elem != NULL) {
        memcpy(out_elem, (char *)list->data + list->len * list->elem_size, list->elem_size);
    }
}

int64_t cqt_list_len(CqtList *list) {
    if (list == NULL) {
        return 0;
    }
    return (int64_t)list->len;
}

#define CQT_NOOP_ELEM_FREE(list) ((void)0)
#define CQT_STR_ELEM_FREE(list) do { \
    if ((list)->data != NULL) { \
        for (size_t i = 0; i < (list)->len; i++) { \
            free((list)->data[i].data); \
        } \
    } \
} while (0)

#define CQT_DEFINE_TYPED_LIST(Suffix, StructName, ElemType, FreeElems)  \
    StructName *cqt_list_##Suffix##_new(size_t initial_cap) {           \
        StructName *list = (StructName *)cqt_xmalloc(sizeof(StructName)); \
        list->len = 0;                                                  \
        list->cap = initial_cap;                                        \
        list->data = (ElemType *)cqt_list_alloc_buf(sizeof(ElemType), initial_cap); \
        return list;                                                    \
    }                                                                   \
    void cqt_list_##Suffix##_free(StructName *list) {                   \
        if (list == NULL) {                                             \
            return;                                                     \
        }                                                               \
        FreeElems(list);                                                \
        free(list->data);                                               \
        free(list);                                                     \
    }                                                                   \
    void cqt_list_##Suffix##_grow(StructName *list) {                   \
        if (list == NULL) {                                             \
            return;                                                     \
        }                                                               \
        list->data = (ElemType *)cqt_list_grow_buf(list->data, &list->cap, sizeof(ElemType)); \
    }

CQT_DEFINE_TYPED_LIST(i64,  CqtListI64,  int64_t, CQT_NOOP_ELEM_FREE)
CQT_DEFINE_TYPED_LIST(f64,  CqtListF64,  double,  CQT_NOOP_ELEM_FREE)
CQT_DEFINE_TYPED_LIST(bool, CqtListBool, bool,    CQT_NOOP_ELEM_FREE)
CQT_DEFINE_TYPED_LIST(str,  CqtListStr,  CqtStr,  CQT_STR_ELEM_FREE)

#undef CQT_DEFINE_TYPED_LIST
#undef CQT_NOOP_ELEM_FREE
#undef CQT_STR_ELEM_FREE

/* Excepciones nopuedor / alataquerl / cuidadorl */

jmp_buf *cqt_try_push(void) {
    if (cqt_try_depth >= CQT_TRY_MAX_DEPTH) {
        fprintf(stderr, "¡NO PUEDOR! Demasiados bloques 'nopuedor' anidados (máximo %d).\n", CQT_TRY_MAX_DEPTH);
        exit(1);
    }
    CqtTryFrame *frame = &cqt_try_stack[cqt_try_depth++];
    frame->arena_mark = cqt_arena_mark();
    return &frame->env;
}

void cqt_try_pop(void) {
    if (cqt_try_depth > 0) {
        cqt_try_depth--;
    }
}

CqtStr cqt_catch_error(void) {
    return cqt_last_error;
}

_Noreturn void cqt_throw(CqtStr msg, const char *file, int line, int col, const char *func) {
    if (cqt_try_depth > 0) {
        cqt_try_depth--;
        CqtTryFrame *frame = &cqt_try_stack[cqt_try_depth];
        cqt_last_error = cqt_arena_reset_keep_str(frame->arena_mark, msg);
        longjmp(frame->env, 1);
    }

    const char *safe_file = file != NULL ? file : "<desconocido>";
    const char *safe_func = func != NULL ? func : "<pecador>";

    fputs("¡NO PUEDOR! Excepción sin capturar en tiempo de ejecución:\n", stderr);
    fputs("  Mensaje: ", stderr);
    if (msg.len > 0 && msg.data != NULL) {
        fwrite(msg.data, 1, msg.len, stderr);
    }
    fputc('\n', stderr);
    fprintf(stderr, "  Dónde:   %s:%d:%d en pecador '%s'\n", safe_file, line, col, safe_func);
    fputs("  ¡Hasta luego, Lucas! (código de salida 1)\n", stderr);
    exit(1);
}

_Noreturn void cqt_throw_div_zero(const char *file, int line, int col, const char *func) {
    cqt_throw(cqt_str_from_lit("¡Cobarderl! División por cero, ¡no puedor!"), file, line, col, func);
}

_Noreturn void cqt_throw_div_overflow(const char *file, int line, int col, const char *func) {
    cqt_throw(cqt_str_from_lit("¡Cobarderl! Desbordamiento en división entera, ¡no puedor!"), file, line, col, func);
}

_Noreturn void cqt_throw_oob(int64_t index, size_t len, const char *file, int line, int col, const char *func) {
    char buf[128];
    snprintf(buf, sizeof(buf),
             "¡Cobarderl! Índice %" PRId64 " fuera de rango (tamaño %zu), ¡no puedor!",
             index, len);
    cqt_throw(cqt_str_from_lit(buf), file, line, col, func);
}

_Noreturn void cqt_throw_empty_pop(const char *file, int line, int col, const char *func) {
    cqt_throw(cqt_str_from_lit("¡No puedor sacar de una lista vacía, fistro!"), file, line, col, func);
}

/* Utilidades internas para rutas y errores de fichero */

static bool cqt_str_has_nul(CqtStr s) {
    return s.len > 0 && s.data != NULL && memchr(s.data, '\0', s.len) != NULL;
}

static _Noreturn void cqt_throw_file_err(
    const char *action, CqtStr path, const char *file, int line, int col, const char *func) {
    CqtStr msg = cqt_str_concat(cqt_str_from_lit("¡No puedor "), cqt_str_from_lit(action));
    msg = cqt_str_concat(msg, cqt_str_from_lit(" el fichero '"));
    msg = cqt_str_concat(msg, path);
    msg = cqt_str_concat(msg, cqt_str_from_lit("'!"));
    cqt_throw(msg, file, line, col, func);
}

/* Ficheros */

CqtStr cqt_file_read(CqtStr path, const char *file, int line, int col, const char *func) {
    if (cqt_str_has_nul(path)) {
        cqt_throw_file_err("leer", path, file, line, col, func);
    }

    char stack_path[512];
    bool is_heap = false;
    char *path_cstr = cqt_str_to_cstr_temp(path, stack_path, sizeof(stack_path), &is_heap);
    FILE *f = fopen(path_cstr, "rb");
    if (is_heap) {
        free(path_cstr);
    }
    if (f == NULL) {
        cqt_throw_file_err("leer", path, file, line, col, func);
    }

    if (fseek(f, 0, SEEK_END) == 0) {
        long sz = ftell(f);
        if (sz > 0 && fseek(f, 0, SEEK_SET) == 0) {
            if ((uint64_t)sz > (uint64_t)(SIZE_MAX - 8u)) {
                fclose(f);
                cqt_throw_file_err("leer", path, file, line, col, func);
            }
            size_t size = (size_t)sz;
            char *buf = (char *)cqt_arena_alloc(size + 1u);
            size_t total = 0;
            while (total < size) {
                size_t n = fread(buf + total, 1, size - total, f);
                if (n == 0) {
                    break;
                }
                total += n;
            }
            bool err = ferror(f) != 0;
            fclose(f);
            if (err) {
                cqt_throw_file_err("leer", path, file, line, col, func);
            }
            buf[total] = '\0';
            CqtStr out;
            out.data = buf;
            out.len = total;
            return out;
        }
        if (fseek(f, 0, SEEK_SET) != 0) {
            fclose(f);
            cqt_throw_file_err("leer", path, file, line, col, func);
        }
    } else {
        clearerr(f);
    }

    char chunk[4096];
    char *tmp = NULL;
    size_t len = 0;
    size_t cap = 0;
    for (;;) {
        size_t n = fread(chunk, 1, sizeof(chunk), f);
        if (n > 0) {
            if (n > SIZE_MAX - 8u - len) {
                free(tmp);
                fclose(f);
                cqt_throw_file_err("leer", path, file, line, col, func);
            }
            if (len + n > cap) {
                size_t new_cap = cap == 0 ? 4096u : cap;
                while (new_cap < len + n) {
                    if (new_cap > SIZE_MAX / 2u) {
                        new_cap = len + n;
                        break;
                    }
                    new_cap *= 2u;
                }
                tmp = (char *)cqt_xrealloc(tmp, new_cap);
                cap = new_cap;
            }
            memcpy(tmp + len, chunk, n);
            len += n;
        }
        if (n < sizeof(chunk)) {
            break;
        }
    }
    bool err = ferror(f) != 0;
    fclose(f);
    if (err) {
        free(tmp);
        cqt_throw_file_err("leer", path, file, line, col, func);
    }
    CqtStr out = cqt_str_arena_from_buf(tmp, len);
    free(tmp);
    return out;
}

static void cqt_file_write_mode(
    CqtStr path, CqtStr content, const char *mode, const char *err_action,
    const char *file, int line, int col, const char *func) {
    if (cqt_str_has_nul(path)) {
        cqt_throw_file_err(err_action, path, file, line, col, func);
    }

    char stack_path[512];
    bool is_heap = false;
    char *path_cstr = cqt_str_to_cstr_temp(path, stack_path, sizeof(stack_path), &is_heap);
    FILE *f = fopen(path_cstr, mode);
    if (is_heap) {
        free(path_cstr);
    }
    if (f == NULL) {
        cqt_throw_file_err(err_action, path, file, line, col, func);
    }

    bool write_ok = true;
    if (content.len > 0 && content.data != NULL) {
        size_t written = fwrite(content.data, 1, content.len, f);
        if (written != content.len || ferror(f) != 0) {
            write_ok = false;
        }
    }
    if (fclose(f) != 0) {
        write_ok = false;
    }
    if (!write_ok) {
        cqt_throw_file_err(err_action, path, file, line, col, func);
    }
}

void cqt_file_write(CqtStr path, CqtStr content, const char *file, int line, int col, const char *func) {
    cqt_file_write_mode(path, content, "wb", "escribir", file, line, col, func);
}

void cqt_file_append(CqtStr path, CqtStr content, const char *file, int line, int col, const char *func) {
    cqt_file_write_mode(path, content, "ab", "añadir en", file, line, col, func);
}

bool cqt_file_exists(CqtStr path) {
    if (cqt_str_has_nul(path)) {
        return false;
    }
    char stack_path[512];
    bool is_heap = false;
    char *path_cstr = cqt_str_to_cstr_temp(path, stack_path, sizeof(stack_path), &is_heap);
    FILE *f = fopen(path_cstr, "rb");
    if (is_heap) {
        free(path_cstr);
    }
    if (f != NULL) {
        fclose(f);
        return true;
    }
    return false;
}

void cqt_file_delete(CqtStr path, const char *file, int line, int col, const char *func) {
    if (cqt_str_has_nul(path)) {
        cqt_throw_file_err("borrar", path, file, line, col, func);
    }
    char stack_path[512];
    bool is_heap = false;
    char *path_cstr = cqt_str_to_cstr_temp(path, stack_path, sizeof(stack_path), &is_heap);
    int rc = remove(path_cstr);
    if (is_heap) {
        free(path_cstr);
    }
    if (rc != 0) {
        cqt_throw_file_err("borrar", path, file, line, col, func);
    }
}

/* Sistema y tiempo */

CqtListStr *cqt_args_list(void) {
    size_t cap = cqt_argc > 0 ? (size_t)cqt_argc : 0u;
    CqtListStr *list = cqt_list_str_new(cap);
    if (cqt_argv != NULL) {
        for (int i = 0; i < cqt_argc; i++) {
            cqt_list_str_push(list, cqt_str_from_lit(cqt_argv[i]));
        }
    }
    return list;
}

CqtStr cqt_env_get(CqtStr name) {
    if (cqt_str_has_nul(name)) {
        return cqt_str_from_lit("");
    }
    char stack_name[256];
    bool is_heap = false;
    char *name_cstr = cqt_str_to_cstr_temp(name, stack_name, sizeof(stack_name), &is_heap);
    const char *val = getenv(name_cstr);
    if (is_heap) {
        free(name_cstr);
    }
    if (val == NULL) {
        return cqt_str_from_lit("");
    }
    return cqt_str_arena_from_buf(val, strlen(val));
}

int64_t cqt_time_ms(void) {
    struct timespec ts;
    if (timespec_get(&ts, TIME_UTC) != TIME_UTC) {
        return 0;
    }
    return (int64_t)ts.tv_sec * (int64_t)1000 + (int64_t)(ts.tv_nsec / 1000000L);
}

void cqt_sleep_ms(int64_t ms) {
    if (ms <= 0) {
        return;
    }
#ifdef _WIN32
    while (ms > 0) {
        DWORD chunk = ms > (int64_t)0x7FFFFFFF ? (DWORD)0x7FFFFFFF : (DWORD)ms;
        Sleep(chunk);
        ms -= (int64_t)chunk;
    }
#else
    struct timespec req;
    req.tv_sec = (time_t)(ms / 1000);
    req.tv_nsec = (long)((ms % 1000) * 1000000L);
    while (nanosleep(&req, &req) == -1 && errno == EINTR) {
    }
#endif
}

int64_t cqt_exec_cmd(CqtStr cmd) {
    if (cqt_str_has_nul(cmd)) {
        return -1;
    }
    char stack_cmd[512];
    bool is_heap = false;
    char *cmd_cstr = cqt_str_to_cstr_temp(cmd, stack_cmd, sizeof(stack_cmd), &is_heap);
    int rc = system(cmd_cstr);
    if (is_heap) {
        free(cmd_cstr);
    }
    return (int64_t)rc;
}

/* Utilidades de texto */

CqtListStr *cqt_str_split(CqtStr s, CqtStr sep) {
    CqtListStr *list = cqt_list_str_new(4u);
    if (sep.len == 0 || sep.data == NULL) {
        if (s.len == 0 || s.data == NULL) {
            return list;
        }
        size_t i = 0;
        while (i < s.len) {
            unsigned char b = (unsigned char)s.data[i];
            size_t expected = 1u;
            if ((b & 0x80u) == 0x00u) {
                expected = 1u;
            } else if ((b & 0xE0u) == 0xC0u) {
                expected = 2u;
            } else if ((b & 0xF0u) == 0xE0u) {
                expected = 3u;
            } else if ((b & 0xF8u) == 0xF0u) {
                expected = 4u;
            }
            size_t cp_len = 1u;
            while (cp_len < expected &&
                   i + cp_len < s.len &&
                   (((unsigned char)s.data[i + cp_len]) & 0xC0u) == 0x80u) {
                cp_len++;
            }
            CqtStr part;
            part.data = s.data + i;
            part.len = cp_len;
            cqt_list_str_push(list, part);
            i += cp_len;
        }
        return list;
    }

    if (s.len == 0 || s.data == NULL) {
        cqt_list_str_push(list, cqt_str_from_lit(""));
        return list;
    }

    size_t start = 0;
    size_t i = 0;
    while (i + sep.len <= s.len) {
        if (memcmp(s.data + i, sep.data, sep.len) == 0) {
            CqtStr part;
            part.data = s.data + start;
            part.len = i - start;
            cqt_list_str_push(list, part);
            i += sep.len;
            start = i;
        } else {
            i++;
        }
    }
    CqtStr tail;
    tail.data = s.data + start;
    tail.len = s.len - start;
    cqt_list_str_push(list, tail);
    return list;
}

bool cqt_str_contains(CqtStr s, CqtStr sub) {
    if (sub.len == 0) {
        return true;
    }
    if (s.data == NULL || sub.data == NULL || sub.len > s.len) {
        return false;
    }
    size_t limit = s.len - sub.len;
    for (size_t i = 0; i <= limit; i++) {
        if (memcmp(s.data + i, sub.data, sub.len) == 0) {
            return true;
        }
    }
    return false;
}

CqtStr cqt_str_replace(CqtStr s, CqtStr old_sub, CqtStr new_sub) {
    if (old_sub.len == 0 || old_sub.data == NULL || s.len == 0 || s.data == NULL || old_sub.len > s.len) {
        return s;
    }

    size_t count = 0;
    size_t i = 0;
    while (i + old_sub.len <= s.len) {
        if (memcmp(s.data + i, old_sub.data, old_sub.len) == 0) {
            count++;
            i += old_sub.len;
        } else {
            i++;
        }
    }
    if (count == 0) {
        return s;
    }

    size_t base_len = s.len - count * old_sub.len;
    if (new_sub.len > 0 && count > (SIZE_MAX - 8u - base_len) / new_sub.len) {
        fprintf(stderr, "¡NO PUEDOR! Desbordamiento de tamaño al reemplazar texto.\n");
        exit(1);
    }
    size_t new_len = base_len + count * new_sub.len;
    char *buf = (char *)cqt_arena_alloc(new_len + 1u);

    size_t out_i = 0;
    i = 0;
    while (i < s.len) {
        if (i + old_sub.len <= s.len && memcmp(s.data + i, old_sub.data, old_sub.len) == 0) {
            if (new_sub.len > 0 && new_sub.data != NULL) {
                memcpy(buf + out_i, new_sub.data, new_sub.len);
                out_i += new_sub.len;
            }
            i += old_sub.len;
        } else {
            buf[out_i++] = s.data[i++];
        }
    }
    buf[new_len] = '\0';

    CqtStr out;
    out.data = buf;
    out.len = new_len;
    return out;
}

static bool cqt_is_trim_space(char c) {
    return c == ' ' || c == '\t' || c == '\r' || c == '\n';
}

CqtStr cqt_str_trim(CqtStr s) {
    if (s.data == NULL || s.len == 0) {
        return cqt_str_arena_from_buf("", 0);
    }
    size_t start = 0;
    while (start < s.len && cqt_is_trim_space(s.data[start])) {
        start++;
    }
    size_t end = s.len;
    while (end > start && cqt_is_trim_space(s.data[end - 1])) {
        end--;
    }
    return cqt_str_arena_from_buf(s.data + start, end - start);
}

static CqtStr cqt_str_transform_ascii(CqtStr s, bool to_upper) {
    if (s.data == NULL || s.len == 0) {
        return cqt_str_arena_from_buf("", 0);
    }
    if (s.len > SIZE_MAX - 8u) {
        fprintf(stderr, "¡NO PUEDOR! Desbordamiento de tamaño en transformación de cadena.\n");
        exit(1);
    }
    char *buf = (char *)cqt_arena_alloc(s.len + 1u);
    for (size_t i = 0; i < s.len; i++) {
        unsigned char c = (unsigned char)s.data[i];
        if (to_upper) {
            if (c >= 'a' && c <= 'z') {
                c = (unsigned char)(c - ('a' - 'A'));
            }
        } else {
            if (c >= 'A' && c <= 'Z') {
                c = (unsigned char)(c + ('a' - 'A'));
            }
        }
        buf[i] = (char)c;
    }
    buf[s.len] = '\0';

    CqtStr out;
    out.data = buf;
    out.len = s.len;
    return out;
}

CqtStr cqt_str_upper(CqtStr s) {
    return cqt_str_transform_ascii(s, true);
}

CqtStr cqt_str_lower(CqtStr s) {
    return cqt_str_transform_ascii(s, false);
}

/* Diccionarios / Mapas dinámicos (maparl[K, V]) */

#define CQT_MAP_INITIAL_CAP ((size_t)16u)
#define CQT_MAP_MISSING_MSG "¡No puedor! La clave no existe en el maparl, fistro!"

typedef enum {
    CQT_MAP_EMPTY = 0,
    CQT_MAP_OCCUPIED = 1,
    CQT_MAP_TOMBSTONE = 2
} CqtMapSlotState;

struct CqtMap {
    CqtMapKeyKind key_kind;
    size_t val_size;
    bool val_is_str;
    size_t cap;
    size_t len;
    size_t tombstones;
    uint8_t *states;
    union {
        CqtStr *str;
        int64_t *i64;
    } keys;
    uint8_t *vals;
};

static uint64_t cqt_hash_str(CqtStr s) {
    uint64_t h = 14695981039346656037ULL;
    if (s.data != NULL) {
        for (size_t i = 0; i < s.len; i++) {
            h ^= (uint64_t)(unsigned char)s.data[i];
            h *= 1099511628211ULL;
        }
    }
    return h;
}

static uint64_t cqt_hash_i64(int64_t key) {
    uint64_t x = (uint64_t)key;
    x += 0x9e3779b97f4a7c15ULL;
    x = (x ^ (x >> 30)) * 0xbf58476d1ce4e5b9ULL;
    x = (x ^ (x >> 27)) * 0x94d049bb133111ebULL;
    return x ^ (x >> 31);
}

static void cqt_map_alloc_storage(
    CqtMapKeyKind key_kind, size_t cap, size_t val_size,
    uint8_t **out_states, void **out_keys, uint8_t **out_vals) {
    size_t key_elem_size = (key_kind == CQT_MAP_KEY_STR) ? sizeof(CqtStr) : sizeof(int64_t);
    if (cap > SIZE_MAX / key_elem_size || cap > SIZE_MAX / val_size) {
        fprintf(stderr, "¡NO PUEDOR! Capacidad de maparl demasiado grande.\n");
        exit(1);
    }
    uint8_t *states = (uint8_t *)cqt_xmalloc(cap);
    memset(states, CQT_MAP_EMPTY, cap);
    *out_states = states;
    *out_keys = cqt_xmalloc(cap * key_elem_size);
    *out_vals = (uint8_t *)cqt_xmalloc(cap * val_size);
}

static void cqt_map_rehash(CqtMap *map) {
    size_t new_cap = map->cap;
    if (map->len * 2u >= map->cap) {
        if (new_cap > SIZE_MAX / 2u) {
            fprintf(stderr, "¡NO PUEDOR! Desbordamiento de capacidad en maparl.\n");
            exit(1);
        }
        new_cap *= 2u;
    }

    uint8_t *new_states = NULL;
    void *new_keys_raw = NULL;
    uint8_t *new_vals = NULL;
    cqt_map_alloc_storage(map->key_kind, new_cap, map->val_size, &new_states, &new_keys_raw, &new_vals);

    size_t mask = new_cap - 1u;
    if (map->key_kind == CQT_MAP_KEY_STR) {
        CqtStr *new_keys = (CqtStr *)new_keys_raw;
        for (size_t i = 0; i < map->cap; i++) {
            if (map->states[i] == CQT_MAP_OCCUPIED) {
                CqtStr k = map->keys.str[i];
                size_t dst = (size_t)(cqt_hash_str(k) & mask);
                while (new_states[dst] != CQT_MAP_EMPTY) {
                    dst = (dst + 1u) & mask;
                }
                new_states[dst] = CQT_MAP_OCCUPIED;
                new_keys[dst] = k;
                memcpy(new_vals + dst * map->val_size, map->vals + i * map->val_size, map->val_size);
            }
        }
        free(map->keys.str);
        map->keys.str = new_keys;
    } else {
        int64_t *new_keys = (int64_t *)new_keys_raw;
        for (size_t i = 0; i < map->cap; i++) {
            if (map->states[i] == CQT_MAP_OCCUPIED) {
                int64_t k = map->keys.i64[i];
                size_t dst = (size_t)(cqt_hash_i64(k) & mask);
                while (new_states[dst] != CQT_MAP_EMPTY) {
                    dst = (dst + 1u) & mask;
                }
                new_states[dst] = CQT_MAP_OCCUPIED;
                new_keys[dst] = k;
                memcpy(new_vals + dst * map->val_size, map->vals + i * map->val_size, map->val_size);
            }
        }
        free(map->keys.i64);
        map->keys.i64 = new_keys;
    }

    free(map->states);
    free(map->vals);
    map->states = new_states;
    map->vals = new_vals;
    map->cap = new_cap;
    map->tombstones = 0;
}

static bool cqt_map_probe_str(const CqtMap *map, CqtStr key, size_t *out_idx) {
    size_t mask = map->cap - 1u;
    size_t idx = (size_t)(cqt_hash_str(key) & mask);
    size_t first_tombstone = (size_t)-1;

    for (size_t step = 0; step < map->cap; step++) {
        uint8_t st = map->states[idx];
        if (st == CQT_MAP_EMPTY) {
            *out_idx = (first_tombstone != (size_t)-1) ? first_tombstone : idx;
            return false;
        }
        if (st == CQT_MAP_TOMBSTONE) {
            if (first_tombstone == (size_t)-1) {
                first_tombstone = idx;
            }
        } else if (cqt_str_eq(map->keys.str[idx], key)) {
            *out_idx = idx;
            return true;
        }
        idx = (idx + 1u) & mask;
    }

    *out_idx = first_tombstone;
    return false;
}

static bool cqt_map_probe_i64(const CqtMap *map, int64_t key, size_t *out_idx) {
    size_t mask = map->cap - 1u;
    size_t idx = (size_t)(cqt_hash_i64(key) & mask);
    size_t first_tombstone = (size_t)-1;

    for (size_t step = 0; step < map->cap; step++) {
        uint8_t st = map->states[idx];
        if (st == CQT_MAP_EMPTY) {
            *out_idx = (first_tombstone != (size_t)-1) ? first_tombstone : idx;
            return false;
        }
        if (st == CQT_MAP_TOMBSTONE) {
            if (first_tombstone == (size_t)-1) {
                first_tombstone = idx;
            }
        } else if (map->keys.i64[idx] == key) {
            *out_idx = idx;
            return true;
        }
        idx = (idx + 1u) & mask;
    }

    *out_idx = first_tombstone;
    return false;
}

static void cqt_map_store_val(CqtMap *map, size_t idx, const void *val) {
    uint8_t *dst = map->vals + idx * map->val_size;
    if (map->val_is_str && map->val_size >= sizeof(CqtStr)) {
        CqtStr dup = cqt_str_heap_dup(*(const CqtStr *)val);
        memcpy(dst, &dup, sizeof(CqtStr));
    } else {
        memcpy(dst, val, map->val_size);
    }
}

static void cqt_map_free_val_at(CqtMap *map, size_t idx) {
    if (map->val_is_str && map->val_size >= sizeof(CqtStr) && map->vals != NULL) {
        CqtStr val_str;
        memcpy(&val_str, map->vals + idx * map->val_size, sizeof(CqtStr));
        free(val_str.data);
        val_str.data = NULL;
        val_str.len = 0;
        memcpy(map->vals + idx * map->val_size, &val_str, sizeof(CqtStr));
    }
}

static void cqt_map_replace_val(CqtMap *map, size_t idx, const void *val) {
    if (map->val_is_str && map->val_size >= sizeof(CqtStr)) {
        CqtStr old_val;
        memcpy(&old_val, map->vals + idx * map->val_size, sizeof(CqtStr));
        CqtStr dup = cqt_str_heap_dup(*(const CqtStr *)val);
        memcpy(map->vals + idx * map->val_size, &dup, sizeof(CqtStr));
        free(old_val.data);
    } else {
        memcpy(map->vals + idx * map->val_size, val, map->val_size);
    }
}

CqtMap *cqt_map_new(CqtMapKeyKind key_kind, size_t val_size, bool val_is_str) {
    if (val_size == 0) {
        val_size = 1;
    }
    CqtMap *map = (CqtMap *)cqt_xmalloc(sizeof(CqtMap));
    map->key_kind = key_kind;
    map->val_size = val_size;
    map->val_is_str = val_is_str;
    map->cap = CQT_MAP_INITIAL_CAP;
    map->len = 0;
    map->tombstones = 0;

    void *keys_raw = NULL;
    cqt_map_alloc_storage(key_kind, map->cap, val_size, &map->states, &keys_raw, &map->vals);
    if (key_kind == CQT_MAP_KEY_STR) {
        map->keys.str = (CqtStr *)keys_raw;
    } else {
        map->keys.i64 = (int64_t *)keys_raw;
    }
    return map;
}

void cqt_map_free(CqtMap *map) {
    if (map == NULL) {
        return;
    }
    if (map->states != NULL) {
        for (size_t i = 0; i < map->cap; i++) {
            if (map->states[i] == CQT_MAP_OCCUPIED) {
                if (map->key_kind == CQT_MAP_KEY_STR && map->keys.str != NULL) {
                    free(map->keys.str[i].data);
                }
                cqt_map_free_val_at(map, i);
            }
        }
    }
    free(map->states);
    if (map->key_kind == CQT_MAP_KEY_STR) {
        free(map->keys.str);
    } else {
        free(map->keys.i64);
    }
    free(map->vals);
    free(map);
}

void cqt_map_set_str(CqtMap *map, CqtStr key, const void *val) {
    if (map == NULL || val == NULL || map->key_kind != CQT_MAP_KEY_STR) {
        return;
    }
    if ((map->len + map->tombstones) * 10u >= map->cap * 7u) {
        cqt_map_rehash(map);
    }
    size_t idx = 0;
    if (cqt_map_probe_str(map, key, &idx)) {
        cqt_map_replace_val(map, idx, val);
        return;
    }
    if (idx == (size_t)-1) {
        cqt_map_rehash(map);
        cqt_map_probe_str(map, key, &idx);
    }
    if (map->states[idx] == CQT_MAP_TOMBSTONE) {
        map->tombstones--;
    }
    map->keys.str[idx] = cqt_str_heap_dup(key);
    cqt_map_store_val(map, idx, val);
    map->states[idx] = CQT_MAP_OCCUPIED;
    map->len++;
}

void cqt_map_set_i64(CqtMap *map, int64_t key, const void *val) {
    if (map == NULL || val == NULL || map->key_kind != CQT_MAP_KEY_I64) {
        return;
    }
    if ((map->len + map->tombstones) * 10u >= map->cap * 7u) {
        cqt_map_rehash(map);
    }
    size_t idx = 0;
    if (cqt_map_probe_i64(map, key, &idx)) {
        cqt_map_replace_val(map, idx, val);
        return;
    }
    if (idx == (size_t)-1) {
        cqt_map_rehash(map);
        cqt_map_probe_i64(map, key, &idx);
    }
    if (map->states[idx] == CQT_MAP_TOMBSTONE) {
        map->tombstones--;
    }
    map->keys.i64[idx] = key;
    cqt_map_store_val(map, idx, val);
    map->states[idx] = CQT_MAP_OCCUPIED;
    map->len++;
}

void *cqt_map_get_str(CqtMap *map, CqtStr key, const char *file, int line, int col, const char *func) {
    size_t idx = 0;
    if (CQT_UNLIKELY(map == NULL || map->key_kind != CQT_MAP_KEY_STR || !cqt_map_probe_str(map, key, &idx))) {
        cqt_throw(cqt_str_from_lit(CQT_MAP_MISSING_MSG), file, line, col, func);
    }
    return map->vals + idx * map->val_size;
}

void *cqt_map_get_i64(CqtMap *map, int64_t key, const char *file, int line, int col, const char *func) {
    size_t idx = 0;
    if (CQT_UNLIKELY(map == NULL || map->key_kind != CQT_MAP_KEY_I64 || !cqt_map_probe_i64(map, key, &idx))) {
        cqt_throw(cqt_str_from_lit(CQT_MAP_MISSING_MSG), file, line, col, func);
    }
    return map->vals + idx * map->val_size;
}

bool cqt_map_has_str(CqtMap *map, CqtStr key) {
    if (map == NULL || map->key_kind != CQT_MAP_KEY_STR) {
        return false;
    }
    size_t idx = 0;
    return cqt_map_probe_str(map, key, &idx);
}

bool cqt_map_has_i64(CqtMap *map, int64_t key) {
    if (map == NULL || map->key_kind != CQT_MAP_KEY_I64) {
        return false;
    }
    size_t idx = 0;
    return cqt_map_probe_i64(map, key, &idx);
}

bool cqt_map_del_str(CqtMap *map, CqtStr key) {
    if (map == NULL || map->key_kind != CQT_MAP_KEY_STR) {
        return false;
    }
    size_t idx = 0;
    if (!cqt_map_probe_str(map, key, &idx)) {
        return false;
    }
    free(map->keys.str[idx].data);
    map->keys.str[idx].data = NULL;
    map->keys.str[idx].len = 0;
    cqt_map_free_val_at(map, idx);
    map->states[idx] = CQT_MAP_TOMBSTONE;
    map->len--;
    map->tombstones++;
    return true;
}

bool cqt_map_del_i64(CqtMap *map, int64_t key) {
    if (map == NULL || map->key_kind != CQT_MAP_KEY_I64) {
        return false;
    }
    size_t idx = 0;
    if (!cqt_map_probe_i64(map, key, &idx)) {
        return false;
    }
    cqt_map_free_val_at(map, idx);
    map->states[idx] = CQT_MAP_TOMBSTONE;
    map->len--;
    map->tombstones++;
    return true;
}

int64_t cqt_map_len(CqtMap *map) {
    if (map == NULL) {
        return 0;
    }
    return (int64_t)map->len;
}

CqtListStr *cqt_map_keys_str(CqtMap *map) {
    size_t init_cap = (map != NULL && map->len > 0) ? map->len : 0u;
    CqtListStr *list = cqt_list_str_new(init_cap);
    if (map == NULL || map->key_kind != CQT_MAP_KEY_STR) {
        return list;
    }
    for (size_t i = 0; i < map->cap; i++) {
        if (map->states[i] == CQT_MAP_OCCUPIED) {
            cqt_list_str_push(list, map->keys.str[i]);
        }
    }
    return list;
}

CqtListI64 *cqt_map_keys_i64(CqtMap *map) {
    size_t init_cap = (map != NULL && map->len > 0) ? map->len : 0u;
    CqtListI64 *list = cqt_list_i64_new(init_cap);
    if (map == NULL || map->key_kind != CQT_MAP_KEY_I64) {
        return list;
    }
    for (size_t i = 0; i < map->cap; i++) {
        if (map->states[i] == CQT_MAP_OCCUPIED) {
            cqt_list_i64_push(list, map->keys.i64[i]);
        }
    }
    return list;
}
