#ifndef CHIQUITO_RT_H
#define CHIQUITO_RT_H

#include <stdint.h>
#include <stddef.h>
#include <stdbool.h>
#include <setjmp.h>
#include <string.h>

#if defined(__GNUC__) || defined(__clang__)
#define CQT_LIKELY(x)   __builtin_expect(!!(x), 1)
#define CQT_UNLIKELY(x) __builtin_expect(!!(x), 0)
#else
#define CQT_LIKELY(x)   (x)
#define CQT_UNLIKELY(x) (x)
#endif

typedef struct {
    char *data;
    size_t len;
} CqtStr;

typedef struct {
    size_t elem_size;
    size_t len;
    size_t cap;
    void *data;
} CqtList;

typedef struct { int64_t *data; size_t len; size_t cap; } CqtListI64;
typedef struct { double  *data; size_t len; size_t cap; } CqtListF64;
typedef struct { bool    *data; size_t len; size_t cap; } CqtListBool;
typedef struct { CqtStr  *data; size_t len; size_t cap; } CqtListStr;

void cqt_rt_init(void);
void cqt_rt_init_args(int argc, char **argv);

/* Arenas automáticas (bump allocator) */
typedef struct CqtArenaChunk {
    struct CqtArenaChunk *prev;
    size_t used;
    size_t cap;
    uint8_t data[];
} CqtArenaChunk;

typedef struct {
    CqtArenaChunk *chunk;
    size_t used;
} CqtArenaMark;

extern CqtArenaChunk *cqt_arena_current;

void *cqt_arena_alloc_slow(size_t size);
CqtArenaMark cqt_arena_mark_slow(void);
void cqt_arena_reset_slow(CqtArenaMark mark);
CqtStr cqt_arena_reset_keep_str(CqtArenaMark mark, CqtStr s);
CqtStr cqt_str_heap_dup(CqtStr s);

static inline void *cqt_arena_alloc(size_t size) {
    size_t aligned = (size + 7u) & ~(size_t)7u;
    if (CQT_LIKELY(cqt_arena_current != NULL && cqt_arena_current->used + aligned <= cqt_arena_current->cap)) {
        void *ptr = cqt_arena_current->data + cqt_arena_current->used;
        cqt_arena_current->used += aligned;
        return ptr;
    }
    return cqt_arena_alloc_slow(aligned);
}

static inline void *cqt_arena_alloc_zeroed(size_t size) {
    void *ptr = cqt_arena_alloc(size);
    memset(ptr, 0, size);
    return ptr;
}

static inline CqtArenaMark cqt_arena_mark(void) {
    if (CQT_UNLIKELY(cqt_arena_current == NULL)) {
        return cqt_arena_mark_slow();
    }
    CqtArenaMark m;
    m.chunk = cqt_arena_current;
    m.used = cqt_arena_current->used;
    return m;
}

static inline void cqt_arena_reset(CqtArenaMark mark) {
    if (CQT_LIKELY(cqt_arena_current == mark.chunk && mark.chunk != NULL)) {
        cqt_arena_current->used = mark.used;
        return;
    }
    cqt_arena_reset_slow(mark);
}

#define CQT_ARENA_COMPACT_THRESHOLD (512u * 1024u)
void cqt_arena_compact_strs_slow(CqtArenaMark mark, CqtStr **live_ptrs, size_t count);

static inline void cqt_arena_maybe_compact_strs(CqtArenaMark mark, CqtStr **live_ptrs, size_t count) {
    if (CQT_LIKELY(cqt_arena_current == mark.chunk &&
                   mark.chunk != NULL &&
                   (cqt_arena_current->used - mark.used) < CQT_ARENA_COMPACT_THRESHOLD)) {
        return;
    }
    cqt_arena_compact_strs_slow(mark, live_ptrs, count);
}

/* Strings */
static inline CqtStr cqt_str_from_lit(const char *s) {
    CqtStr out;
    out.data = (char *)(s ? s : "");
    out.len = s ? strlen(s) : 0;
    return out;
}
CqtStr cqt_str_concat(CqtStr a, CqtStr b);
bool cqt_str_eq(CqtStr a, CqtStr b);
int64_t cqt_str_len(CqtStr s);

/* Ficheros */
CqtStr cqt_file_read(CqtStr path, const char *file, int line, int col, const char *func);
void cqt_file_write(CqtStr path, CqtStr content, const char *file, int line, int col, const char *func);
void cqt_file_append(CqtStr path, CqtStr content, const char *file, int line, int col, const char *func);
bool cqt_file_exists(CqtStr path);
void cqt_file_delete(CqtStr path, const char *file, int line, int col, const char *func);

/* Sistema y tiempo */
CqtListStr *cqt_args_list(void);
CqtStr cqt_env_get(CqtStr name);
int64_t cqt_time_ms(void);
void cqt_sleep_ms(int64_t ms);
int64_t cqt_exec_cmd(CqtStr cmd);

/* Utilidades de texto (asignadas en arena cuando crean texto nuevo) */
CqtListStr *cqt_str_split(CqtStr s, CqtStr sep);
bool cqt_str_contains(CqtStr s, CqtStr sub);
CqtStr cqt_str_replace(CqtStr s, CqtStr old_sub, CqtStr new_sub);
CqtStr cqt_str_trim(CqtStr s);
CqtStr cqt_str_upper(CqtStr s);
CqtStr cqt_str_lower(CqtStr s);

/* Conversiones */
CqtStr cqt_i64_to_str(int64_t v);
CqtStr cqt_f64_to_str(double v);
CqtStr cqt_bool_to_str(bool v);
int64_t cqt_str_to_i64(CqtStr s, const char *file, int line, int col, const char *func);
double cqt_str_to_f64(CqtStr s, const char *file, int line, int col, const char *func);

/* Excepciones nopuedor / alataquerl / cuidadorl */
#define CQT_TRY_MAX_DEPTH 256
jmp_buf *cqt_try_push(void);
void cqt_try_pop(void);
CqtStr cqt_catch_error(void);
_Noreturn void cqt_throw(CqtStr msg, const char *file, int line, int col, const char *func);
_Noreturn void cqt_throw_div_zero(const char *file, int line, int col, const char *func);
_Noreturn void cqt_throw_div_overflow(const char *file, int line, int col, const char *func);
_Noreturn void cqt_throw_oob(int64_t index, size_t len, const char *file, int line, int col, const char *func);
_Noreturn void cqt_throw_empty_pop(const char *file, int line, int col, const char *func);

/* Aritmética segura */
static inline int64_t cqt_div_i64(int64_t a, int64_t b, const char *file, int line, int col, const char *func) {
    if (CQT_UNLIKELY(b == 0)) {
        cqt_throw_div_zero(file, line, col, func);
    }
    if (CQT_UNLIKELY(a == INT64_MIN && b == -1)) {
        cqt_throw_div_overflow(file, line, col, func);
    }
    return a / b;
}

static inline int64_t cqt_mod_i64(int64_t a, int64_t b, const char *file, int line, int col, const char *func) {
    if (CQT_UNLIKELY(b == 0)) {
        cqt_throw_div_zero(file, line, col, func);
    }
    if (CQT_UNLIKELY(a == INT64_MIN && b == -1)) {
        return 0;
    }
    return a % b;
}

static inline double cqt_div_f64(double a, double b, const char *file, int line, int col, const char *func) {
    if (CQT_UNLIKELY(b == 0.0)) {
        cqt_throw_div_zero(file, line, col, func);
    }
    return a / b;
}

/* Entrada / Salida */
void cqt_print_i64(int64_t v);
void cqt_print_f64(double v);
void cqt_print_bool(bool v);
void cqt_print_str(CqtStr s);
void cqt_print_list_i64(CqtListI64 *list);
void cqt_print_list_f64(CqtListF64 *list);
void cqt_print_list_bool(CqtListBool *list);
void cqt_print_list_str(CqtListStr *list);
CqtStr cqt_read_line(void);

/* Listas dinámicas genéricas (para listas anidadas u otros tipos) */
CqtList *cqt_list_new(size_t elem_size, size_t initial_cap);
void cqt_list_free(CqtList *list);
void cqt_list_push(CqtList *list, const void *elem);
void *cqt_list_at(CqtList *list, int64_t index, const char *file, int line, int col, const char *func);
void cqt_list_pop(CqtList *list, void *out_elem, const char *file, int line, int col, const char *func);
int64_t cqt_list_len(CqtList *list);

/* Listas dinámicas monomorfizadas */
#define CQT_IDENTITY(x) (x)

#define CQT_DECLARE_TYPED_LIST(Suffix, StructName, ElemType, PushTransform)                                  \
    StructName *cqt_list_##Suffix##_new(size_t initial_cap);                                                 \
    void cqt_list_##Suffix##_free(StructName *list);                                                         \
    void cqt_list_##Suffix##_grow(StructName *list);                                                         \
    static inline void cqt_list_##Suffix##_push(StructName *list, ElemType val) {                            \
        if (CQT_UNLIKELY(list->len >= list->cap)) {                                                          \
            cqt_list_##Suffix##_grow(list);                                                                  \
        }                                                                                                    \
        list->data[list->len++] = PushTransform(val);                                                        \
    }                                                                                                        \
    static inline ElemType *cqt_list_##Suffix##_at(                                                          \
        StructName *list, int64_t index, const char *file, int line, int col, const char *func) {            \
        if (CQT_UNLIKELY((uint64_t)index >= (uint64_t)list->len)) {                                          \
            cqt_throw_oob(index, list->len, file, line, col, func);                                          \
        }                                                                                                    \
        return &list->data[(size_t)index];                                                                   \
    }                                                                                                        \
    static inline ElemType cqt_list_##Suffix##_pop(                                                          \
        StructName *list, const char *file, int line, int col, const char *func) {                           \
        if (CQT_UNLIKELY(list->len == 0)) {                                                                  \
            cqt_throw_empty_pop(file, line, col, func);                                                      \
        }                                                                                                    \
        return list->data[--list->len];                                                                      \
    }                                                                                                        \
    static inline int64_t cqt_list_##Suffix##_len(StructName *list) {                                        \
        return (int64_t)list->len;                                                                           \
    }

CQT_DECLARE_TYPED_LIST(i64,  CqtListI64,  int64_t, CQT_IDENTITY)
CQT_DECLARE_TYPED_LIST(f64,  CqtListF64,  double,  CQT_IDENTITY)
CQT_DECLARE_TYPED_LIST(bool, CqtListBool, bool,    CQT_IDENTITY)
CQT_DECLARE_TYPED_LIST(str,  CqtListStr,  CqtStr,  cqt_str_heap_dup)

#undef CQT_DECLARE_TYPED_LIST
#undef CQT_IDENTITY

/* Diccionarios / Mapas dinámicos (maparl[K, V]) */
typedef enum {
    CQT_MAP_KEY_STR = 0,
    CQT_MAP_KEY_I64 = 1
} CqtMapKeyKind;

typedef struct CqtMap CqtMap;

CqtMap *cqt_map_new(CqtMapKeyKind key_kind, size_t val_size, bool val_is_str);
void cqt_map_free(CqtMap *map);
void cqt_map_set_str(CqtMap *map, CqtStr key, const void *val);
void cqt_map_set_i64(CqtMap *map, int64_t key, const void *val);
void *cqt_map_get_str(CqtMap *map, CqtStr key, const char *file, int line, int col, const char *func);
void *cqt_map_get_i64(CqtMap *map, int64_t key, const char *file, int line, int col, const char *func);
bool cqt_map_has_str(CqtMap *map, CqtStr key);
bool cqt_map_has_i64(CqtMap *map, int64_t key);
bool cqt_map_del_str(CqtMap *map, CqtStr key);
bool cqt_map_del_i64(CqtMap *map, int64_t key);
int64_t cqt_map_len(CqtMap *map);
CqtListStr *cqt_map_keys_str(CqtMap *map);
CqtListI64 *cqt_map_keys_i64(CqtMap *map);

#endif
