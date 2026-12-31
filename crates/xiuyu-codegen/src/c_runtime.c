/* 锈语 (Xiuyu) C99 原生后端内联运行时 —— 零外部依赖 */
#ifndef _WIN32
#ifndef _POSIX_C_SOURCE
#define _POSIX_C_SOURCE 200809L
#endif
#endif
#ifdef _WIN32
#include <windows.h>
#include <shellapi.h>
#include <io.h>
#include <fcntl.h>
#else
#include <unistd.h>
#include <fcntl.h>
#include <sys/wait.h>
#endif
#include <stdio.h>
#include <stdlib.h>
#include <stdint.h>
#include <stdbool.h>
#include <string.h>
#include <wchar.h>
#include <errno.h>
#include <limits.h>

/* ── 基础字符串类型 XiuyuStr ──
 * cap / owned 用于可变字符串的几何扩容：
 * 仅 owned 且 cap 充足的堆缓冲区可原地追加；字面量、切片等共享视图只读，
 * 追加时总是分配新缓冲区，绝不改写或 realloc 静态/共享数据。
 */
typedef struct {
    const char* data;
    int64_t len;
    int64_t cap;
    int owned;
} XiuyuStr;

/* ── 基础整数向量 XiuyuVecI64 ── */
typedef struct {
    int64_t* data;
    int64_t len;
    int64_t cap;
} XiuyuVecI64;

typedef struct XyVal XyVal;
typedef struct XyFields XyFields;
typedef struct XyEnumData XyEnumData;
typedef struct XyVecData XyVecData;
typedef struct XyTupleData XyTupleData;
typedef struct XyClosureData XyClosureData;
typedef struct XyField XyField;
typedef struct XyRangeData XyRangeData;

typedef enum {
    XY_UNIT = 0,
    XY_INT,
    XY_FLOAT,
    XY_BOOL,
    XY_CHAR,
    XY_STR,
    XY_VEC,
    XY_STRUCT,
    XY_ENUM,
    XY_TUPLE,
    XY_REF,
    XY_CLOSURE,
    XY_RANGE
} XyTag;

typedef XyVal (*XyClosureFn)(XyVal** env, int64_t nargs, XyVal* args);

struct XyRangeData {
    int64_t start;
    int64_t end;
    int inclusive;
};

struct XyVal {
    int tag;
    union {
        int64_t i;
        double f;
        int b;
        uint32_t c;
        XiuyuStr s;
        XyVecData* v;
        XyFields* st;
        XyEnumData* en;
        XyTupleData* tup;
        XyVal* ref;
        XyClosureData* cl;
        XyRangeData rng;
    } u;
};

struct XyField {
    const char* name;
    XyVal value;
};

struct XyFields {
    const char* type_name;
    int64_t len;
    XyField* items;
};

struct XyEnumData {
    const char* type_name;
    const char* variant;
    int64_t len;
    XyVal* fields;
};

struct XyVecData {
    int64_t len;
    int64_t cap;
    XyVal* items;
};

struct XyTupleData {
    int64_t len;
    XyVal* items;
};

struct XyClosureData {
    XyClosureFn fn;
    int64_t nenv;
    XyVal** env;
};

/* ── 前向声明 ── */
void xy_panic_str(const char* msg);
void* xy_alloc(int64_t n);
void* xy_realloc(void* p, int64_t n);
int64_t xy_parse_i64_arg(XyVal v);
XyVal xy_unit(void);
XyVal xy_int(int64_t x);
XyVal xy_float(double x);
XyVal xy_bool(int b);
XyVal xy_char(uint32_t c);
XyVal xy_str_val_static(const char* s);
XyVal xy_str_val_owned(XiuyuStr s);
XyVal xy_unref(XyVal v);
XyVal xy_clone_value(XyVal v);
XiuyuStr xy_value_to_str(XyVal v);
int xy_values_equal(XyVal a, XyVal b);
int xy_compare(XyVal a, XyVal b);

/* ── 内存与控制台 ── */
void* xy_alloc(int64_t n) {
    void* p = malloc((size_t)(n > 0 ? n : 1));
    if (!p) {
        fprintf(stderr, "内存分配失败\n");
        exit(1);
    }
    return p;
}

void* xy_realloc(void* p, int64_t n) {
    void* q = realloc(p, (size_t)(n > 0 ? n : 1));
    if (!q) {
        fprintf(stderr, "内存分配失败\n");
        exit(1);
    }
    return q;
}

void xy_init_console(void) {
#ifdef _WIN32
    SetConsoleOutputCP(65001);
    _setmode(_fileno(stdout), _O_BINARY);
    _setmode(_fileno(stderr), _O_BINARY);
#endif
}

void xy_panic_str(const char* msg) {
    fflush(stdout);
    fprintf(stderr, "%s\n", msg);
    fflush(stderr);
    exit(1);
}

XyVal xy_panic_val(const char* msg) {
    xy_panic_str(msg);
    return xy_unit();
}

/* ── 动态缓冲区 ── */
typedef struct {
    char* data;
    int64_t len;
    int64_t cap;
} XyBuf;

void xy_buf_init(XyBuf* b) {
    b->cap = 64;
    b->len = 0;
    b->data = (char*)xy_alloc(b->cap);
    b->data[0] = '\0';
}

void xy_buf_reserve(XyBuf* b, int64_t extra) {
    if (b->len + extra + 1 > b->cap) {
        while (b->len + extra + 1 > b->cap) {
            b->cap *= 2;
        }
        b->data = (char*)xy_realloc(b->data, b->cap);
    }
}

void xy_buf_push_bytes(XyBuf* b, const char* s, int64_t n) {
    xy_buf_reserve(b, n);
    if (n > 0) {
        memcpy(b->data + b->len, s, (size_t)n);
    }
    b->len += n;
    b->data[b->len] = '\0';
}

void xy_buf_push_cstr(XyBuf* b, const char* s) {
    xy_buf_push_bytes(b, s, (int64_t)strlen(s));
}

void xy_buf_push_char(XyBuf* b, char c) {
    xy_buf_reserve(b, 1);
    b->data[b->len++] = c;
    b->data[b->len] = '\0';
}

void xy_buf_push_str(XyBuf* b, XiuyuStr s) {
    xy_buf_push_bytes(b, s.data, s.len);
}

void xy_buf_push_i64(XyBuf* b, int64_t v) {
    char tmp[32];
    snprintf(tmp, sizeof(tmp), "%lld", (long long)v);
    xy_buf_push_cstr(b, tmp);
}

XiuyuStr xy_buf_finish(XyBuf* b) {
    XiuyuStr s;
    s.data = b->data;
    s.len = b->len;
    s.cap = b->cap;
    s.owned = 1;
    return s;
}

/* ── UTF-8 工具 ── */
int xy_utf8_encode(uint32_t c, char* out) {
    if (c < 0x80) {
        out[0] = (char)c;
        return 1;
    }
    if (c < 0x800) {
        out[0] = (char)(0xC0 | (c >> 6));
        out[1] = (char)(0x80 | (c & 0x3F));
        return 2;
    }
    if (c < 0x10000) {
        out[0] = (char)(0xE0 | (c >> 12));
        out[1] = (char)(0x80 | ((c >> 6) & 0x3F));
        out[2] = (char)(0x80 | (c & 0x3F));
        return 3;
    }
    out[0] = (char)(0xF0 | (c >> 18));
    out[1] = (char)(0x80 | ((c >> 12) & 0x3F));
    out[2] = (char)(0x80 | ((c >> 6) & 0x3F));
    out[3] = (char)(0x80 | (c & 0x3F));
    return 4;
}

uint32_t xy_utf8_decode(const char* s, int64_t len, int64_t* pos) {
    unsigned char b0 = (unsigned char)s[*pos];
    uint32_t c;
    int extra;
    int i;
    if (b0 < 0x80) {
        c = b0;
        extra = 0;
    } else if ((b0 & 0xE0) == 0xC0) {
        c = (uint32_t)(b0 & 0x1F);
        extra = 1;
    } else if ((b0 & 0xF0) == 0xE0) {
        c = (uint32_t)(b0 & 0x0F);
        extra = 2;
    } else {
        c = (uint32_t)(b0 & 0x07);
        extra = 3;
    }
    (*pos)++;
    for (i = 0; i < extra && *pos < len; i++) {
        c = (c << 6) | (uint32_t)((unsigned char)s[*pos] & 0x3F);
        (*pos)++;
    }
    return c;
}

/* ── XiuyuStr 辅助函数 ── */
XiuyuStr xy_str_from_len(const char* data, int64_t len) {
    XiuyuStr s;
    s.data = data;
    s.len = len;
    s.cap = 0;
    s.owned = 0;
    return s;
}

XiuyuStr xy_str_from(const char* data) {
    return xy_str_from_len(data, (int64_t)strlen(data));
}

XiuyuStr xy_str_new(void) {
    return xy_str_from_len("", 0);
}

int64_t xy_str_byte_len(XiuyuStr s) {
    return s.len;
}

int64_t xy_str_len(XiuyuStr s) {
    int64_t n = 0;
    int64_t i;
    for (i = 0; i < s.len; i++) {
        if (((unsigned char)s.data[i] & 0xC0) != 0x80) {
            n++;
        }
    }
    return n;
}

XiuyuStr xy_str_alloc(int64_t len) {
    char* buf;
    XiuyuStr s;
    if (len < 0) {
        len = 0;
    }
    buf = (char*)xy_alloc(len + 1);
    buf[len] = '\0';
    s.data = buf;
    s.len = len;
    s.cap = len + 1;
    s.owned = 1;
    return s;
}

XiuyuStr xy_str_clone(XiuyuStr s) {
    XiuyuStr r = xy_str_alloc(s.len);
    if (s.len > 0) {
        memcpy((void*)r.data, s.data, (size_t)s.len);
    }
    return r;
}

XiuyuStr xy_str_concat(XiuyuStr a, XiuyuStr b) {
    XiuyuStr r = xy_str_alloc(a.len + b.len);
    if (a.len > 0) {
        memcpy((void*)r.data, a.data, (size_t)a.len);
    }
    if (b.len > 0) {
        memcpy((void*)(r.data + a.len), b.data, (size_t)b.len);
    }
    return r;
}

/* 为可增长字符串预留 extra 个额外字节（不含结尾 NUL）。
 * 采用几何（倍增）扩容；若当前缓冲区是静态/共享视图（owned == 0），
 * 总是分配新堆缓冲区并复制，绝不直接 realloc 外部/共享指针。 */
static void xy_str_reserve_extra(XiuyuStr* s, int64_t extra) {
    int64_t need;
    int64_t newcap;
    char* nb;
    if (extra <= 0) {
        return;
    }
    if (s->len < 0 || extra > INT64_MAX - s->len - 1) {
        xy_panic_str("字串长度溢出");
    }
    need = s->len + extra + 1;
    if (s->owned && s->cap >= need) {
        return;
    }
    if (s->owned && s->cap > s->len) {
        newcap = s->cap;
        if (newcap < 64) {
            newcap = 64;
        }
        while (newcap < need) {
            if (newcap > INT64_MAX / 2) {
                newcap = need;
                break;
            }
            newcap *= 2;
        }
    } else {
        newcap = need < 64 ? 64 : need;
    }
    nb = (char*)xy_alloc(newcap);
    if (s->len > 0 && s->data) {
        memcpy(nb, s->data, (size_t)s->len);
    }
    nb[s->len] = '\0';
    s->data = nb;
    s->cap = newcap;
    s->owned = 1;
}

static void xy_str_push_byte(XiuyuStr* s, int64_t byte) {
    if (byte < 0 || byte > 127) {
        return;
    }
    xy_str_reserve_extra(s, 1);
    ((char*)s->data)[s->len] = (char)byte;
    s->len += 1;
    ((char*)s->data)[s->len] = '\0';
}

void xy_str_append(XiuyuStr* a, XiuyuStr b) {
    if (b.len <= 0) {
        return;
    }
    xy_str_reserve_extra(a, b.len);
    memcpy((void*)(a->data + a->len), b.data, (size_t)b.len);
    a->len += b.len;
    ((char*)a->data)[a->len] = '\0';
}

int xy_str_eq(XiuyuStr a, XiuyuStr b) {
    if (a.len != b.len) {
        return 0;
    }
    if (a.len == 0) {
        return 1;
    }
    return memcmp(a.data, b.data, (size_t)a.len) == 0;
}

int xy_str_contains(XiuyuStr a, XiuyuStr b) {
    int64_t i;
    if (b.len == 0) {
        return 1;
    }
    if (b.len > a.len) {
        return 0;
    }
    for (i = 0; i + b.len <= a.len; i++) {
        if (memcmp(a.data + i, b.data, (size_t)b.len) == 0) {
            return 1;
        }
    }
    return 0;
}

int xy_str_cmp(XiuyuStr a, XiuyuStr b) {
    int64_t n = a.len < b.len ? a.len : b.len;
    int r = n > 0 ? memcmp(a.data, b.data, (size_t)n) : 0;
    if (r != 0) {
        return r < 0 ? -1 : 1;
    }
    if (a.len < b.len) {
        return -1;
    }
    if (a.len > b.len) {
        return 1;
    }
    return 0;
}

/* 判断 pos 是否为合法的 UTF-8 代码点边界（0 与 len 恒为边界）。 */
static int xy_utf8_is_boundary(const char* data, int64_t len, int64_t pos) {
    if (pos < 0 || pos > len) {
        return 0;
    }
    if (pos == 0 || pos == len) {
        return 1;
    }
    return (((unsigned char)data[pos]) & 0xC0) != 0x80;
}

/* 严格校验一段字节是否为合法 UTF-8（拒绝过长编码、代理区与超范围码点）。 */
static int xy_utf8_validate(const char* data, int64_t len) {
    int64_t i = 0;
    while (i < len) {
        unsigned char c = (unsigned char)data[i];
        if (c < 0x80) {
            i++;
        } else if (c >= 0xC2 && c <= 0xDF) {
            if (i + 1 >= len || (((unsigned char)data[i + 1]) & 0xC0) != 0x80) {
                return 0;
            }
            i += 2;
        } else if (c >= 0xE0 && c <= 0xEF) {
            unsigned char c1;
            unsigned char c2;
            uint32_t cp;
            if (i + 2 >= len) {
                return 0;
            }
            c1 = (unsigned char)data[i + 1];
            c2 = (unsigned char)data[i + 2];
            if ((c1 & 0xC0) != 0x80 || (c2 & 0xC0) != 0x80) {
                return 0;
            }
            cp = ((uint32_t)(c & 0x0F) << 12) | ((uint32_t)(c1 & 0x3F) << 6) | (uint32_t)(c2 & 0x3F);
            if (cp < 0x800 || (cp >= 0xD800 && cp <= 0xDFFF)) {
                return 0;
            }
            i += 3;
        } else if (c >= 0xF0 && c <= 0xF4) {
            unsigned char c1;
            unsigned char c2;
            unsigned char c3;
            uint32_t cp;
            if (i + 3 >= len) {
                return 0;
            }
            c1 = (unsigned char)data[i + 1];
            c2 = (unsigned char)data[i + 2];
            c3 = (unsigned char)data[i + 3];
            if ((c1 & 0xC0) != 0x80 || (c2 & 0xC0) != 0x80 || (c3 & 0xC0) != 0x80) {
                return 0;
            }
            cp = ((uint32_t)(c & 0x07) << 18) | ((uint32_t)(c1 & 0x3F) << 12) |
                 ((uint32_t)(c2 & 0x3F) << 6) | (uint32_t)(c3 & 0x3F);
            if (cp < 0x10000 || cp > 0x10FFFF) {
                return 0;
            }
            i += 4;
        } else {
            return 0;
        }
    }
    return 1;
}

/* 按 UTF-8 字节半开区间 [start, end) 切片；区间或边界不合法时返回空串。 */
static XiuyuStr xy_str_slice_bytes(XiuyuStr s, int64_t start, int64_t end) {
    if (start < 0 || end < start || end > s.len) {
        return xy_str_new();
    }
    if (!xy_utf8_is_boundary(s.data, s.len, start) || !xy_utf8_is_boundary(s.data, s.len, end)) {
        return xy_str_new();
    }
    if (end == start) {
        return xy_str_new();
    }
    if (!xy_utf8_validate(s.data + start, end - start)) {
        return xy_str_new();
    }
    return xy_str_from_len(s.data + start, end - start);
}

XiuyuStr xy_str_upper(XiuyuStr s) {
    XiuyuStr r = xy_str_alloc(s.len);
    int64_t i;
    for (i = 0; i < s.len; i++) {
        char c = s.data[i];
        if (c >= 'a' && c <= 'z') {
            c = (char)(c - 'a' + 'A');
        }
        ((char*)r.data)[i] = c;
    }
    return r;
}

XiuyuStr xy_str_lower(XiuyuStr s) {
    XiuyuStr r = xy_str_alloc(s.len);
    int64_t i;
    for (i = 0; i < s.len; i++) {
        char c = s.data[i];
        if (c >= 'A' && c <= 'Z') {
            c = (char)(c - 'A' + 'a');
        }
        ((char*)r.data)[i] = c;
    }
    return r;
}

XiuyuStr xy_str_replace(XiuyuStr s, XiuyuStr from, XiuyuStr to) {
    int64_t count = 0;
    int64_t i = 0;
    int64_t newlen;
    int64_t oi = 0;
    XiuyuStr r;
    if (from.len <= 0) {
        return xy_str_clone(s);
    }
    if (s.len >= from.len) {
        while (i + from.len <= s.len) {
            if (memcmp(s.data + i, from.data, (size_t)from.len) == 0) {
                count++;
                i += from.len;
            } else {
                i++;
            }
        }
    }
    newlen = s.len + count * (to.len - from.len);
    r = xy_str_alloc(newlen);
    i = 0;
    while (i < s.len) {
        if (i + from.len <= s.len && memcmp(s.data + i, from.data, (size_t)from.len) == 0) {
            if (to.len > 0) {
                memcpy((void*)(r.data + oi), to.data, (size_t)to.len);
            }
            oi += to.len;
            i += from.len;
        } else {
            ((char*)r.data)[oi++] = s.data[i++];
        }
    }
    return r;
}

XiuyuStr xy_str_trim(XiuyuStr s) {
    int64_t a = 0;
    int64_t b = s.len;
    while (a < b) {
        char c = s.data[a];
        if (c == ' ' || c == '\t' || c == '\n' || c == '\r') {
            a++;
        } else {
            break;
        }
    }
    while (b > a) {
        char c = s.data[b - 1];
        if (c == ' ' || c == '\t' || c == '\n' || c == '\r') {
            b--;
        } else {
            break;
        }
    }
    return xy_str_from_len(s.data + a, b - a);
}

int xy_parse_i64(XiuyuStr s, int64_t* out) {
    int64_t i = 0;
    int neg = 0;
    uint64_t v = 0;
    uint64_t limit;
    s = xy_str_trim(s);
    if (s.len == 0) {
        return 0;
    }
    if (s.data[0] == '+' || s.data[0] == '-') {
        neg = s.data[0] == '-';
        i = 1;
    }
    if (i >= s.len) {
        return 0;
    }
    limit = neg ? ((uint64_t)INT64_MAX + 1u) : (uint64_t)INT64_MAX;
    for (; i < s.len; i++) {
        char c = s.data[i];
        unsigned d;
        if (c < '0' || c > '9') {
            return 0;
        }
        d = (unsigned)(c - '0');
        if (v > (limit - (uint64_t)d) / 10u) {
            return 0;
        }
        v = v * 10u + (uint64_t)d;
    }
    if (neg) {
        if (v == (uint64_t)INT64_MAX + 1u) {
            *out = INT64_MIN;
        } else {
            *out = -(int64_t)v;
        }
    } else {
        *out = (int64_t)v;
    }
    return 1;
}

int xy_parse_f64(XiuyuStr s, double* out) {
    char* buf;
    char* endp = 0;
    double v;
    int ok;
    s = xy_str_trim(s);
    buf = (char*)xy_alloc(s.len + 1);
    if (s.len > 0) {
        memcpy(buf, s.data, (size_t)s.len);
    }
    buf[s.len] = '\0';
    v = strtod(buf, &endp);
    ok = (endp != buf && endp != 0 && *endp == '\0');
    free(buf);
    if (!ok) {
        return 0;
    }
    *out = v;
    return 1;
}

XiuyuStr xy_str_debug(XiuyuStr s) {
    XyBuf b;
    int64_t i = 0;
    xy_buf_init(&b);
    xy_buf_push_char(&b, '"');
    while (i < s.len) {
        unsigned char c = (unsigned char)s.data[i];
        if (c == '"') {
            xy_buf_push_cstr(&b, "\\\"");
            i++;
        } else if (c == '\\') {
            xy_buf_push_cstr(&b, "\\\\");
            i++;
        } else if (c == '\n') {
            xy_buf_push_cstr(&b, "\\n");
            i++;
        } else if (c == '\r') {
            xy_buf_push_cstr(&b, "\\r");
            i++;
        } else if (c == '\t') {
            xy_buf_push_cstr(&b, "\\t");
            i++;
        } else if (c < 0x20) {
            char tmp[16];
            snprintf(tmp, sizeof(tmp), "\\u{%x}", (unsigned)c);
            xy_buf_push_cstr(&b, tmp);
            i++;
        } else {
            xy_buf_push_char(&b, (char)c);
            i++;
        }
    }
    xy_buf_push_char(&b, '"');
    return xy_buf_finish(&b);
}

XiuyuStr xy_char_debug(uint32_t c) {
    char utf[4];
    int n = xy_utf8_encode(c, utf);
    XyBuf b;
    xy_buf_init(&b);
    xy_buf_push_char(&b, '\'');
    if (c == '\'') {
        xy_buf_push_cstr(&b, "\\'");
    } else if (c == '\\') {
        xy_buf_push_cstr(&b, "\\\\");
    } else if (c == '\n') {
        xy_buf_push_cstr(&b, "\\n");
    } else if (c == '\r') {
        xy_buf_push_cstr(&b, "\\r");
    } else if (c == '\t') {
        xy_buf_push_cstr(&b, "\\t");
    } else if (c < 0x20) {
        char tmp[16];
        snprintf(tmp, sizeof(tmp), "\\u{%x}", (unsigned)c);
        xy_buf_push_cstr(&b, tmp);
    } else {
        xy_buf_push_bytes(&b, utf, n);
    }
    xy_buf_push_char(&b, '\'');
    return xy_buf_finish(&b);
}

XiuyuStr xy_char_to_str(uint32_t c) {
    char utf[4];
    int n = xy_utf8_encode(c, utf);
    XiuyuStr r = xy_str_alloc(n);
    memcpy((void*)r.data, utf, (size_t)n);
    return r;
}

/* ── 基础值构造器 ── */
XyVal xy_unit(void) {
    XyVal v;
    memset(&v, 0, sizeof(v));
    v.tag = XY_UNIT;
    return v;
}

XyVal xy_int(int64_t x) {
    XyVal v;
    memset(&v, 0, sizeof(v));
    v.tag = XY_INT;
    v.u.i = x;
    return v;
}

XyVal xy_float(double x) {
    XyVal v;
    memset(&v, 0, sizeof(v));
    v.tag = XY_FLOAT;
    v.u.f = x;
    return v;
}

XyVal xy_bool(int b) {
    XyVal v;
    memset(&v, 0, sizeof(v));
    v.tag = XY_BOOL;
    v.u.b = b ? 1 : 0;
    return v;
}

XyVal xy_char(uint32_t c) {
    XyVal v;
    memset(&v, 0, sizeof(v));
    v.tag = XY_CHAR;
    v.u.c = c;
    return v;
}

XyVal xy_str_val_static(const char* s) {
    XyVal v;
    memset(&v, 0, sizeof(v));
    v.tag = XY_STR;
    v.u.s = xy_str_from(s);
    return v;
}

XyVal xy_str_val_owned(XiuyuStr s) {
    XyVal v;
    memset(&v, 0, sizeof(v));
    v.tag = XY_STR;
    v.u.s = s;
    return v;
}

XyVal xy_ref(XyVal* p) {
    XyVal v;
    memset(&v, 0, sizeof(v));
    v.tag = XY_REF;
    v.u.ref = p;
    return v;
}

XyVal* xy_deref(XyVal* v) {
    int guard = 0;
    while (v && v->tag == XY_REF) {
        v = v->u.ref;
        guard++;
        if (guard > 128) {
            xy_panic_str("引用解引用层级过深（可能存在循环引用）");
        }
    }
    return v;
}

XyVal xy_unref(XyVal v) {
    int guard = 0;
    while (v.tag == XY_REF) {
        v = *v.u.ref;
        guard++;
        if (guard > 128) {
            xy_panic_str("引用解引用层级过深（可能存在循环引用）");
        }
    }
    return v;
}

XyVal* xy_ref_target(XyVal v) {
    if (v.tag != XY_REF) {
        xy_panic_str("无法解引用非引用值");
    }
    return v.u.ref;
}

XyVal xy_deref_once(XyVal v) {
    if (v.tag != XY_REF) {
        xy_panic_str("无法解引用非引用值");
    }
    return *v.u.ref;
}

XyVal* xy_box_copy(XyVal v) {
    XyVal* p = (XyVal*)xy_alloc((int64_t)sizeof(XyVal));
    *p = v;
    return p;
}

const char* xy_type_label(XyVal* p) {
    switch (p->tag) {
        case XY_UNIT:
            return "空";
        case XY_INT:
            return "整数";
        case XY_FLOAT:
            return "浮点数";
        case XY_BOOL:
            return "布尔";
        case XY_CHAR:
            return "字符";
        case XY_STR:
            return "字串";
        case XY_VEC:
            return "向量/数组";
        case XY_STRUCT:
            return p->u.st->type_name;
        case XY_ENUM:
            if (p->u.en->type_name && p->u.en->type_name[0]) {
                return p->u.en->type_name;
            }
            if (strcmp(p->u.en->variant, "有") == 0 || strcmp(p->u.en->variant, "无") == 0) {
                return "选项";
            }
            if (strcmp(p->u.en->variant, "成功") == 0 || strcmp(p->u.en->variant, "失败") == 0) {
                return "结果";
            }
            return "枚举";
        case XY_TUPLE:
            return "元组";
        case XY_REF:
            return "引用";
        case XY_CLOSURE:
            return "闭包";
        case XY_RANGE:
            return "范围";
    }
    return "未知";
}

/* ── Option / Result 构造辅助 ── */
XyVal xy_enum_new(const char* type_name, const char* variant, int64_t n, const XyVal* fields);
XyVal xy_some(XyVal v) {
    XyVal f = v;
    return xy_enum_new("", "有", 1, &f);
}
XyVal xy_none(void) {
    return xy_enum_new("", "无", 0, 0);
}
XyVal xy_ok(XyVal v) {
    XyVal f = v;
    return xy_enum_new("", "成功", 1, &f);
}
XyVal xy_err(XyVal v) {
    XyVal f = v;
    return xy_enum_new("", "失败", 1, &f);
}

/* ── 向量 / 元组 / 结构体 / 枚举 / 范围 ── */
XyVecData* xy_vec_data_new(int64_t cap) {
    XyVecData* v = (XyVecData*)xy_alloc((int64_t)sizeof(XyVecData));
    v->len = 0;
    v->cap = cap > 0 ? cap : 4;
    v->items = (XyVal*)xy_alloc((int64_t)(sizeof(XyVal) * (size_t)v->cap));
    return v;
}

void xy_vec_push_data(XyVecData* v, XyVal x) {
    if (v->len >= v->cap) {
        v->cap = v->cap * 2 + 4;
        v->items = (XyVal*)xy_realloc(v->items, (int64_t)(sizeof(XyVal) * (size_t)v->cap));
    }
    v->items[v->len++] = x;
}

XyVal xy_vec_new(int64_t n, const XyVal* items) {
    XyVecData* v = xy_vec_data_new(n > 0 ? n : 4);
    XyVal r;
    int64_t i;
    for (i = 0; i < n; i++) {
        xy_vec_push_data(v, items[i]);
    }
    memset(&r, 0, sizeof(r));
    r.tag = XY_VEC;
    r.u.v = v;
    return r;
}

XyVal xy_vec_empty(void) {
    return xy_vec_new(0, 0);
}

XyVal xy_tuple_new(int64_t n, const XyVal* items) {
    XyTupleData* t = (XyTupleData*)xy_alloc((int64_t)sizeof(XyTupleData));
    XyVal r;
    int64_t i;
    t->len = n;
    t->items = n > 0 ? (XyVal*)xy_alloc((int64_t)(sizeof(XyVal) * (size_t)n)) : 0;
    for (i = 0; i < n; i++) {
        t->items[i] = items[i];
    }
    memset(&r, 0, sizeof(r));
    r.tag = XY_TUPLE;
    r.u.tup = t;
    return r;
}

XyVal xy_tuple_get(XyVal v, int64_t idx) {
    XyVal u = xy_unref(v);
    if (u.tag != XY_TUPLE || idx < 0 || idx >= u.u.tup->len) {
        xy_panic_str("元组索引越界");
    }
    return u.u.tup->items[idx];
}

XyVal* xy_tuple_ptr(XyVal* cell, int64_t idx) {
    XyVal* u = xy_deref(cell);
    if (u->tag != XY_TUPLE || idx < 0 || idx >= u->u.tup->len) {
        xy_panic_str("元组索引越界");
    }
    return &u->u.tup->items[idx];
}

XyVal xy_struct_new(const char* type_name, int64_t n, const XyField* fields) {
    XyFields* st = (XyFields*)xy_alloc((int64_t)sizeof(XyFields));
    XyVal r;
    int64_t i;
    st->type_name = type_name;
    st->len = n;
    st->items = n > 0 ? (XyField*)xy_alloc((int64_t)(sizeof(XyField) * (size_t)n)) : 0;
    for (i = 0; i < n; i++) {
        st->items[i] = fields[i];
    }
    memset(&r, 0, sizeof(r));
    r.tag = XY_STRUCT;
    r.u.st = st;
    return r;
}

XyVal* xy_field_ptr(XyVal* cell, const char* name) {
    XyVal* b = xy_deref(cell);
    int64_t i;
    if (b->tag != XY_STRUCT) {
        char tmp[512];
        snprintf(tmp, sizeof(tmp), "无法在类型 `%s` 上访问字段 `%s`", xy_type_label(b), name);
        xy_panic_str(tmp);
    }
    for (i = 0; i < b->u.st->len; i++) {
        if (strcmp(b->u.st->items[i].name, name) == 0) {
            return &b->u.st->items[i].value;
        }
    }
    {
        char tmp[512];
        snprintf(tmp, sizeof(tmp), "结构体 `%s` 不存在字段 `%s`", b->u.st->type_name, name);
        xy_panic_str(tmp);
    }
    return 0;
}

XyVal xy_field_read(XyVal v, const char* name) {
    XyVal u = xy_unref(v);
    return *xy_field_ptr(&u, name);
}

XyVal xy_enum_new(const char* type_name, const char* variant, int64_t n, const XyVal* fields) {
    XyEnumData* e = (XyEnumData*)xy_alloc((int64_t)sizeof(XyEnumData));
    XyVal r;
    int64_t i;
    e->type_name = type_name;
    e->variant = variant;
    e->len = n;
    e->fields = n > 0 ? (XyVal*)xy_alloc((int64_t)(sizeof(XyVal) * (size_t)n)) : 0;
    for (i = 0; i < n; i++) {
        e->fields[i] = fields[i];
    }
    memset(&r, 0, sizeof(r));
    r.tag = XY_ENUM;
    r.u.en = e;
    return r;
}

XyVal xy_enum_field(XyVal v, int64_t idx) {
    XyVal u = xy_unref(v);
    if (u.tag != XY_ENUM || idx < 0 || idx >= u.u.en->len) {
        xy_panic_str("枚举变体字段索引越界");
    }
    return u.u.en->fields[idx];
}

XyVal xy_enum_first(XyVal v) {
    XyVal u = xy_unref(v);
    if (u.tag != XY_ENUM || u.u.en->len <= 0) {
        return xy_unit();
    }
    return u.u.en->fields[0];
}

XyVal xy_range_val(int64_t start, int64_t end, int inclusive) {
    XyVal v;
    memset(&v, 0, sizeof(v));
    v.tag = XY_RANGE;
    v.u.rng.start = start;
    v.u.rng.end = end;
    v.u.rng.inclusive = inclusive ? 1 : 0;
    return v;
}

/* ── 闭包 ── */
XyVal** xy_env_new(int64_t n) {
    if (n <= 0) {
        return 0;
    }
    return (XyVal**)xy_alloc((int64_t)(sizeof(XyVal*) * (size_t)n));
}

XyVal xy_closure_new(XyClosureFn fn, int64_t nenv, XyVal** env) {
    XyClosureData* c = (XyClosureData*)xy_alloc((int64_t)sizeof(XyClosureData));
    XyVal r;
    c->fn = fn;
    c->nenv = nenv;
    c->env = env;
    memset(&r, 0, sizeof(r));
    r.tag = XY_CLOSURE;
    r.u.cl = c;
    return r;
}

XyVal xy_call_closure(XyVal callee, int64_t nargs, XyVal* args) {
    XyVal u = xy_unref(callee);
    if (u.tag != XY_CLOSURE) {
        char tmp[256];
        snprintf(tmp, sizeof(tmp), "类型 `%s` 不是可调用对象", xy_type_label(&u));
        xy_panic_str(tmp);
    }
    return u.u.cl->fn(u.u.cl->env, nargs, args);
}

XyVal xy_arg_at(XyVal* args, int64_t nargs, int64_t idx) {
    if (idx < 0 || idx >= nargs) {
        char tmp[128];
        snprintf(tmp, sizeof(tmp), "参数数量不足：缺少第 %lld 个参数", (long long)(idx + 1));
        xy_panic_str(tmp);
    }
    return args[idx];
}

void xy_check_nargs(const char* who, int64_t nargs, int64_t want) {
    if (nargs != want) {
        char tmp[256];
        snprintf(tmp, sizeof(tmp), "`%s` 需要 %lld 个参数，但传入了 %lld 个", who, (long long)want, (long long)nargs);
        xy_panic_str(tmp);
    }
}

/* ── 整数向量 XiuyuVecI64 辅助操作 ── */
XiuyuVecI64 xy_veci64_new(void) {
    XiuyuVecI64 v;
    v.cap = 4;
    v.len = 0;
    v.data = (int64_t*)xy_alloc((int64_t)(sizeof(int64_t) * (size_t)v.cap));
    return v;
}

void xy_veci64_push(XiuyuVecI64* v, int64_t x) {
    if (v->len >= v->cap) {
        v->cap = v->cap * 2 + 4;
        v->data = (int64_t*)xy_realloc(v->data, (int64_t)(sizeof(int64_t) * (size_t)v->cap));
    }
    v->data[v->len++] = x;
}

int64_t xy_veci64_len(XiuyuVecI64* v) {
    return v->len;
}

int xy_veci64_is_empty(XiuyuVecI64* v) {
    return v->len == 0;
}

int64_t xy_veci64_pop(XiuyuVecI64* v, int64_t* out) {
    if (v->len == 0) {
        return 0;
    }
    v->len--;
    *out = v->data[v->len];
    return 1;
}

int64_t xy_veci64_get(XiuyuVecI64* v, int64_t idx) {
    if (idx < 0 || idx >= v->len) {
        xy_panic_str("XiuyuVecI64 下标越界");
    }
    return v->data[idx];
}

void xy_veci64_set(XiuyuVecI64* v, int64_t idx, int64_t val) {
    if (idx < 0 || idx >= v->len) {
        xy_panic_str("XiuyuVecI64 下标越界");
    }
    v->data[idx] = val;
}

/* ── 克隆 ── */
XyVal xy_clone_value(XyVal v) {
    XyVal u = xy_unref(v);
    switch (u.tag) {
        case XY_STR:
            return xy_str_val_owned(xy_str_clone(u.u.s));
        case XY_VEC: {
            XyVecData* nv = xy_vec_data_new(u.u.v->len > 0 ? u.u.v->len : 4);
            XyVal r;
            int64_t i;
            for (i = 0; i < u.u.v->len; i++) {
                xy_vec_push_data(nv, xy_clone_value(u.u.v->items[i]));
            }
            memset(&r, 0, sizeof(r));
            r.tag = XY_VEC;
            r.u.v = nv;
            return r;
        }
        case XY_TUPLE: {
            XyTupleData* nt = (XyTupleData*)xy_alloc((int64_t)sizeof(XyTupleData));
            XyVal r;
            int64_t i;
            nt->len = u.u.tup->len;
            nt->items = nt->len > 0 ? (XyVal*)xy_alloc((int64_t)(sizeof(XyVal) * (size_t)nt->len)) : 0;
            for (i = 0; i < nt->len; i++) {
                nt->items[i] = xy_clone_value(u.u.tup->items[i]);
            }
            memset(&r, 0, sizeof(r));
            r.tag = XY_TUPLE;
            r.u.tup = nt;
            return r;
        }
        case XY_STRUCT: {
            XyFields* st = (XyFields*)xy_alloc((int64_t)sizeof(XyFields));
            XyVal r;
            int64_t i;
            st->type_name = u.u.st->type_name;
            st->len = u.u.st->len;
            st->items = st->len > 0 ? (XyField*)xy_alloc((int64_t)(sizeof(XyField) * (size_t)st->len)) : 0;
            for (i = 0; i < st->len; i++) {
                st->items[i].name = u.u.st->items[i].name;
                st->items[i].value = xy_clone_value(u.u.st->items[i].value);
            }
            memset(&r, 0, sizeof(r));
            r.tag = XY_STRUCT;
            r.u.st = st;
            return r;
        }
        case XY_ENUM: {
            XyEnumData* e = (XyEnumData*)xy_alloc((int64_t)sizeof(XyEnumData));
            XyVal r;
            int64_t i;
            e->type_name = u.u.en->type_name;
            e->variant = u.u.en->variant;
            e->len = u.u.en->len;
            e->fields = e->len > 0 ? (XyVal*)xy_alloc((int64_t)(sizeof(XyVal) * (size_t)e->len)) : 0;
            for (i = 0; i < e->len; i++) {
                e->fields[i] = xy_clone_value(u.u.en->fields[i]);
            }
            memset(&r, 0, sizeof(r));
            r.tag = XY_ENUM;
            r.u.en = e;
            return r;
        }
        default:
            return u;
    }
}

XyVal xy_vec_repeat(XyVal val, int64_t n) {
    XyVal r;
    if (n < 0 || n > 10000000) {
        xy_panic_str("数组重复长度无效");
    }
    if (n == 0) {
        return xy_vec_empty();
    }
    {
        XyVal* buf = (XyVal*)xy_alloc((int64_t)(sizeof(XyVal) * (size_t)n));
        int64_t i;
        for (i = 0; i < n; i++) {
            buf[i] = xy_clone_value(val);
        }
        r = xy_vec_new(n, buf);
        free(buf);
    }
    return r;
}

/* ── 索引与整数取值 ── */
int64_t xy_as_int(XyVal v) {
    XyVal u = xy_unref(v);
    if (u.tag == XY_INT) {
        return u.u.i;
    }
    if (u.tag == XY_BOOL) {
        return u.u.b ? 1 : 0;
    }
    if (u.tag == XY_CHAR) {
        return (int64_t)u.u.c;
    }
    if (u.tag == XY_FLOAT) {
        return (int64_t)u.u.f;
    }
    xy_panic_str("期望整数值");
    return 0;
}

XyVal* xy_index_ptr(XyVal* cell, int64_t idx) {
    XyVal* t = xy_deref(cell);
    if (t->tag != XY_VEC) {
        char tmp[256];
        snprintf(tmp, sizeof(tmp), "无法对类型 `%s` 使用下标赋值", xy_type_label(t));
        xy_panic_str(tmp);
    }
    if (idx < 0) {
        char tmp[128];
        snprintf(tmp, sizeof(tmp), "下标不能为负数: %lld", (long long)idx);
        xy_panic_str(tmp);
    }
    if (idx >= t->u.v->len) {
        char tmp[160];
        snprintf(tmp, sizeof(tmp), "下标越界：索引 %lld，向量长度 %lld", (long long)idx, (long long)t->u.v->len);
        xy_panic_str(tmp);
    }
    return &t->u.v->items[idx];
}

XyVal xy_index_read(XyVal v, int64_t idx) {
    XyVal u = xy_unref(v);
    if (u.tag == XY_VEC) {
        if (idx < 0) {
            char tmp[128];
            snprintf(tmp, sizeof(tmp), "下标不能为负数: %lld", (long long)idx);
            xy_panic_str(tmp);
        }
        if (idx >= u.u.v->len) {
            char tmp[160];
            snprintf(tmp, sizeof(tmp), "下标越界：索引 %lld，向量长度 %lld", (long long)idx, (long long)u.u.v->len);
            xy_panic_str(tmp);
        }
        return u.u.v->items[idx];
    }
    if (u.tag == XY_STR) {
        int64_t n = xy_str_len(u.u.s);
        if (idx < 0) {
            char tmp[128];
            snprintf(tmp, sizeof(tmp), "下标不能为负数: %lld", (long long)idx);
            xy_panic_str(tmp);
        }
        if (idx >= n) {
            char tmp[160];
            snprintf(tmp, sizeof(tmp), "下标越界：索引 %lld，字符长度 %lld", (long long)idx, (long long)n);
            xy_panic_str(tmp);
        }
        {
            int64_t pos = 0;
            int64_t cur = 0;
            uint32_t ch = 0;
            while (cur <= idx && pos < u.u.s.len) {
                ch = xy_utf8_decode(u.u.s.data, u.u.s.len, &pos);
                cur++;
            }
            return xy_char(ch);
        }
    }
    {
        char tmp[256];
        snprintf(tmp, sizeof(tmp), "无法对类型 `%s` 使用下标访问", xy_type_label(&u));
        xy_panic_str(tmp);
    }
    return xy_unit();
}

/* ── 迭代器抽象 ── */
int64_t xy_iter_len(XyVal v) {
    XyVal u = xy_unref(v);
    if (u.tag == XY_RANGE) {
        int64_t start = u.u.rng.start;
        int64_t end = u.u.rng.end;
        int64_t cnt;
        if (start > end) {
            return 0;
        }
        if (u.u.rng.inclusive) {
            int64_t stop;
            if (end == INT64_MAX) {
                xy_panic_str("范围上界溢出");
            }
            stop = end + 1;
            cnt = stop > start ? stop - start : 0;
        } else {
            cnt = end > start ? end - start : 0;
        }
        if (cnt > 5000000) {
            char tmp[128];
            snprintf(tmp, sizeof(tmp), "范围过大（%lld 个元素），无法展开迭代", (long long)cnt);
            xy_panic_str(tmp);
        }
        return cnt;
    }
    if (u.tag == XY_VEC) {
        return u.u.v->len;
    }
    if (u.tag == XY_STR) {
        return xy_str_len(u.u.s);
    }
    {
        char tmp[256];
        snprintf(tmp, sizeof(tmp), "无法对类型 `%s` 进行迭代", xy_type_label(&u));
        xy_panic_str(tmp);
    }
    return 0;
}

XyVal xy_iter_get(XyVal v, int64_t i) {
    XyVal u = xy_unref(v);
    if (u.tag == XY_RANGE) {
        return xy_int(u.u.rng.start + i);
    }
    if (u.tag == XY_VEC) {
        return u.u.v->items[i];
    }
    if (u.tag == XY_STR) {
        int64_t pos = 0;
        int64_t cur = 0;
        uint32_t ch = 0;
        while (cur <= i && pos < u.u.s.len) {
            ch = xy_utf8_decode(u.u.s.data, u.u.s.len, &pos);
            cur++;
        }
        return xy_char(ch);
    }
    return xy_unit();
}

XyVal xy_vec_from_val(XyVal v) {
    int64_t n = xy_iter_len(v);
    XyVal* buf = n > 0 ? (XyVal*)xy_alloc((int64_t)(sizeof(XyVal) * (size_t)n)) : 0;
    int64_t i;
    XyVal r;
    for (i = 0; i < n; i++) {
        buf[i] = xy_iter_get(v, i);
    }
    r = xy_vec_new(n, buf);
    if (buf) {
        free(buf);
    }
    return r;
}

/* ── 值比较 ── */
int xy_values_equal(XyVal a, XyVal b) {
    XyVal x = xy_unref(a);
    XyVal y = xy_unref(b);
    if (x.tag == XY_INT && y.tag == XY_FLOAT) {
        return (double)x.u.i == y.u.f;
    }
    if (x.tag == XY_FLOAT && y.tag == XY_INT) {
        return x.u.f == (double)y.u.i;
    }
    if (x.tag != y.tag) {
        return 0;
    }
    switch (x.tag) {
        case XY_UNIT:
            return 1;
        case XY_INT:
            return x.u.i == y.u.i;
        case XY_FLOAT:
            return x.u.f == y.u.f;
        case XY_BOOL:
            return x.u.b == y.u.b;
        case XY_CHAR:
            return x.u.c == y.u.c;
        case XY_STR:
            return xy_str_eq(x.u.s, y.u.s);
        case XY_VEC: {
            int64_t i;
            if (x.u.v->len != y.u.v->len) {
                return 0;
            }
            for (i = 0; i < x.u.v->len; i++) {
                if (!xy_values_equal(x.u.v->items[i], y.u.v->items[i])) {
                    return 0;
                }
            }
            return 1;
        }
        case XY_TUPLE: {
            int64_t i;
            if (x.u.tup->len != y.u.tup->len) {
                return 0;
            }
            for (i = 0; i < x.u.tup->len; i++) {
                if (!xy_values_equal(x.u.tup->items[i], y.u.tup->items[i])) {
                    return 0;
                }
            }
            return 1;
        }
        case XY_STRUCT: {
            int64_t i;
            if (strcmp(x.u.st->type_name, y.u.st->type_name) != 0 || x.u.st->len != y.u.st->len) {
                return 0;
            }
            for (i = 0; i < x.u.st->len; i++) {
                int64_t j;
                int found = 0;
                for (j = 0; j < y.u.st->len; j++) {
                    if (strcmp(x.u.st->items[i].name, y.u.st->items[j].name) == 0) {
                        if (!xy_values_equal(x.u.st->items[i].value, y.u.st->items[j].value)) {
                            return 0;
                        }
                        found = 1;
                        break;
                    }
                }
                if (!found) {
                    return 0;
                }
            }
            return 1;
        }
        case XY_ENUM: {
            int64_t i;
            if (strcmp(x.u.en->type_name, y.u.en->type_name) != 0 ||
                strcmp(x.u.en->variant, y.u.en->variant) != 0 || x.u.en->len != y.u.en->len) {
                return 0;
            }
            for (i = 0; i < x.u.en->len; i++) {
                if (!xy_values_equal(x.u.en->fields[i], y.u.en->fields[i])) {
                    return 0;
                }
            }
            return 1;
        }
        case XY_RANGE:
            return x.u.rng.start == y.u.rng.start && x.u.rng.end == y.u.rng.end &&
                   x.u.rng.inclusive == y.u.rng.inclusive;
        case XY_CLOSURE:
            return x.u.cl == y.u.cl;
        default:
            return 0;
    }
}

int xy_compare(XyVal a, XyVal b) {
    XyVal x = xy_unref(a);
    XyVal y = xy_unref(b);
    if ((x.tag == XY_INT || x.tag == XY_FLOAT) && (y.tag == XY_INT || y.tag == XY_FLOAT)) {
        double dx = x.tag == XY_INT ? (double)x.u.i : x.u.f;
        double dy = y.tag == XY_INT ? (double)y.u.i : y.u.f;
        if (dx < dy) {
            return -1;
        }
        if (dx > dy) {
            return 1;
        }
        return 0;
    }
    if (x.tag == XY_STR && y.tag == XY_STR) {
        return xy_str_cmp(x.u.s, y.u.s);
    }
    if (x.tag == XY_CHAR && y.tag == XY_CHAR) {
        return x.u.c < y.u.c ? -1 : (x.u.c > y.u.c ? 1 : 0);
    }
    if (x.tag == XY_BOOL && y.tag == XY_BOOL) {
        return x.u.b < y.u.b ? -1 : (x.u.b > y.u.b ? 1 : 0);
    }
    {
        char tmp[256];
        snprintf(tmp, sizeof(tmp), "无法比较类型 `%s` 与 `%s`", xy_type_label(&x), xy_type_label(&y));
        xy_panic_str(tmp);
    }
    return 0;
}

/* ── 算术与位运算 ── */
int xy_truthy(XyVal v) {
    XyVal u = xy_unref(v);
    if (u.tag == XY_BOOL) {
        return u.u.b;
    }
    if (u.tag == XY_INT) {
        return u.u.i != 0;
    }
    if (u.tag == XY_FLOAT) {
        return u.u.f != 0.0;
    }
    {
        char tmp[256];
        snprintf(tmp, sizeof(tmp), "条件表达式必须是布尔值，实际得到 `%s`", xy_type_label(&u));
        xy_panic_str(tmp);
    }
    return 0;
}

XyVal xy_add(XyVal a, XyVal b) {
    XyVal x = xy_unref(a);
    XyVal y = xy_unref(b);
    if (x.tag == XY_STR && y.tag == XY_STR) {
        return xy_str_val_owned(xy_str_concat(x.u.s, y.u.s));
    }
    if (x.tag == XY_INT && y.tag == XY_INT) {
        if ((y.u.i > 0 && x.u.i > INT64_MAX - y.u.i) || (y.u.i < 0 && x.u.i < INT64_MIN - y.u.i)) {
            xy_panic_str("整数加法溢出");
        }
        return xy_int(x.u.i + y.u.i);
    }
    if ((x.tag == XY_INT || x.tag == XY_FLOAT) && (y.tag == XY_INT || y.tag == XY_FLOAT)) {
        double dx = x.tag == XY_INT ? (double)x.u.i : x.u.f;
        double dy = y.tag == XY_INT ? (double)y.u.i : y.u.f;
        return xy_float(dx + dy);
    }
    {
        char tmp[256];
        snprintf(tmp, sizeof(tmp), "无法对类型 `%s` 与 `%s` 执行加法运算", xy_type_label(&x), xy_type_label(&y));
        xy_panic_str(tmp);
    }
    return xy_unit();
}

XyVal xy_sub(XyVal a, XyVal b) {
    XyVal x = xy_unref(a);
    XyVal y = xy_unref(b);
    if (x.tag == XY_INT && y.tag == XY_INT) {
        if ((y.u.i < 0 && x.u.i > INT64_MAX + y.u.i) || (y.u.i > 0 && x.u.i < INT64_MIN + y.u.i)) {
            xy_panic_str("整数减法溢出");
        }
        return xy_int(x.u.i - y.u.i);
    }
    if ((x.tag == XY_INT || x.tag == XY_FLOAT) && (y.tag == XY_INT || y.tag == XY_FLOAT)) {
        double dx = x.tag == XY_INT ? (double)x.u.i : x.u.f;
        double dy = y.tag == XY_INT ? (double)y.u.i : y.u.f;
        return xy_float(dx - dy);
    }
    {
        char tmp[256];
        snprintf(tmp, sizeof(tmp), "无法对类型 `%s` 与 `%s` 执行减法运算", xy_type_label(&x), xy_type_label(&y));
        xy_panic_str(tmp);
    }
    return xy_unit();
}

XyVal xy_mul(XyVal a, XyVal b) {
    XyVal x = xy_unref(a);
    XyVal y = xy_unref(b);
    if (x.tag == XY_INT && y.tag == XY_INT) {
        int64_t p = x.u.i;
        int64_t q = y.u.i;
        if (p != 0) {
            if (p > 0) {
                if (q > INT64_MAX / p || q < INT64_MIN / p) {
                    xy_panic_str("整数乘法溢出");
                }
            } else {
                if (p == -1 && q == INT64_MIN) {
                    xy_panic_str("整数乘法溢出");
                } else if (p != -1 && (q > INT64_MIN / p || q < INT64_MAX / p)) {
                    xy_panic_str("整数乘法溢出");
                }
            }
        }
        return xy_int(x.u.i * y.u.i);
    }
    if ((x.tag == XY_INT || x.tag == XY_FLOAT) && (y.tag == XY_INT || y.tag == XY_FLOAT)) {
        double dx = x.tag == XY_INT ? (double)x.u.i : x.u.f;
        double dy = y.tag == XY_INT ? (double)y.u.i : y.u.f;
        return xy_float(dx * dy);
    }
    {
        char tmp[256];
        snprintf(tmp, sizeof(tmp), "无法对类型 `%s` 与 `%s` 执行乘法运算", xy_type_label(&x), xy_type_label(&y));
        xy_panic_str(tmp);
    }
    return xy_unit();
}

XyVal xy_div(XyVal a, XyVal b) {
    XyVal x = xy_unref(a);
    XyVal y = xy_unref(b);
    if (x.tag == XY_INT && y.tag == XY_INT) {
        if (y.u.i == 0) {
            xy_panic_str("除数不能为零");
        }
        if (x.u.i == INT64_MIN && y.u.i == -1) {
            xy_panic_str("整数除法溢出");
        }
        return xy_int(x.u.i / y.u.i);
    }
    if ((x.tag == XY_INT || x.tag == XY_FLOAT) && (y.tag == XY_INT || y.tag == XY_FLOAT)) {
        double dy = y.tag == XY_INT ? (double)y.u.i : y.u.f;
        double dx = x.tag == XY_INT ? (double)x.u.i : x.u.f;
        if (y.tag == XY_INT && y.u.i == 0) {
            xy_panic_str("除数不能为零");
        }
        return xy_float(dx / dy);
    }
    {
        char tmp[256];
        snprintf(tmp, sizeof(tmp), "无法对类型 `%s` 与 `%s` 执行除法运算", xy_type_label(&x), xy_type_label(&y));
        xy_panic_str(tmp);
    }
    return xy_unit();
}

double xy_fmod(double a, double b) {
    double q;
    if (b == 0.0) {
        return 0.0 / 0.0;
    }
    q = a / b;
    if (q < 0) {
        q = -q;
        q = (double)(int64_t)q;
        return a - (-q) * b;
    }
    q = (double)(int64_t)q;
    return a - q * b;
}

XyVal xy_rem(XyVal a, XyVal b) {
    XyVal x = xy_unref(a);
    XyVal y = xy_unref(b);
    if (x.tag == XY_INT && y.tag == XY_INT) {
        if (y.u.i == 0) {
            xy_panic_str("取余运算的除数不能为零");
        }
        if (x.u.i == INT64_MIN && y.u.i == -1) {
            xy_panic_str("整数取余溢出");
        }
        return xy_int(x.u.i % y.u.i);
    }
    if (x.tag == XY_FLOAT && y.tag == XY_FLOAT) {
        return xy_float(xy_fmod(x.u.f, y.u.f));
    }
    {
        char tmp[256];
        snprintf(tmp, sizeof(tmp), "无法对类型 `%s` 与 `%s` 执行取余运算", xy_type_label(&x), xy_type_label(&y));
        xy_panic_str(tmp);
    }
    return xy_unit();
}

XyVal xy_neg(XyVal v) {
    XyVal u = xy_unref(v);
    if (u.tag == XY_INT) {
        if (u.u.i == INT64_MIN) {
            xy_panic_str("整数取负溢出");
        }
        return xy_int(-u.u.i);
    }
    if (u.tag == XY_FLOAT) {
        return xy_float(-u.u.f);
    }
    {
        char tmp[256];
        snprintf(tmp, sizeof(tmp), "无法对 `%s` 取负", xy_type_label(&u));
        xy_panic_str(tmp);
    }
    return xy_unit();
}

XyVal xy_not(XyVal v) {
    XyVal u = xy_unref(v);
    if (u.tag == XY_BOOL) {
        return xy_bool(!u.u.b);
    }
    if (u.tag == XY_INT) {
        return xy_int(~u.u.i);
    }
    {
        char tmp[256];
        snprintf(tmp, sizeof(tmp), "无法对 `%s` 执行逻辑/按位取反", xy_type_label(&u));
        xy_panic_str(tmp);
    }
    return xy_unit();
}

XyVal xy_bit_op(XyVal a, XyVal b, int op) {
    XyVal x = xy_unref(a);
    XyVal y = xy_unref(b);
    int64_t r;
    if (x.tag != XY_INT || y.tag != XY_INT) {
        xy_panic_str("位运算要求两侧均为整数");
    }
    if (op == 0) {
        r = x.u.i & y.u.i;
    } else if (op == 1) {
        r = x.u.i | y.u.i;
    } else if (op == 2) {
        r = x.u.i ^ y.u.i;
    } else if (op == 3) {
        if (y.u.i < 0 || y.u.i >= 64) {
            xy_panic_str("移位位数无效");
        }
        r = (int64_t)((uint64_t)x.u.i << (unsigned)y.u.i);
    } else {
        if (y.u.i < 0 || y.u.i >= 64) {
            xy_panic_str("移位位数无效");
        }
        r = x.u.i >> (unsigned)y.u.i;
    }
    return xy_int(r);
}

/* ── 类型转换 ── */
XyVal xy_cast_int(XyVal v) {
    XyVal u = xy_unref(v);
    if (u.tag == XY_INT) {
        return u;
    }
    if (u.tag == XY_FLOAT) {
        return xy_int((int64_t)u.u.f);
    }
    if (u.tag == XY_BOOL) {
        return xy_int(u.u.b ? 1 : 0);
    }
    if (u.tag == XY_CHAR) {
        return xy_int((int64_t)u.u.c);
    }
    if (u.tag == XY_STR) {
        int64_t out = 0;
        if (xy_parse_i64(u.u.s, &out)) {
            return xy_int(out);
        }
        {
            XyBuf b;
            xy_buf_init(&b);
            xy_buf_push_cstr(&b, "无法将字串 `");
            xy_buf_push_str(&b, u.u.s);
            xy_buf_push_cstr(&b, "` 转换为整数");
            xy_panic_str(b.data);
        }
    }
    xy_panic_str("无法转换为整数");
    return xy_int(0);
}

XyVal xy_cast_float(XyVal v) {
    XyVal u = xy_unref(v);
    if (u.tag == XY_FLOAT) {
        return u;
    }
    if (u.tag == XY_INT) {
        return xy_float((double)u.u.i);
    }
    if (u.tag == XY_STR) {
        double out = 0.0;
        if (xy_parse_f64(u.u.s, &out)) {
            return xy_float(out);
        }
        {
            XyBuf b;
            xy_buf_init(&b);
            xy_buf_push_cstr(&b, "无法将字串 `");
            xy_buf_push_str(&b, u.u.s);
            xy_buf_push_cstr(&b, "` 转换为浮点数");
            xy_panic_str(b.data);
        }
    }
    xy_panic_str("无法转换为浮点数");
    return xy_float(0.0);
}

XyVal xy_cast_bool(XyVal v) {
    XyVal u = xy_unref(v);
    if (u.tag == XY_BOOL) {
        return u;
    }
    if (u.tag == XY_INT) {
        return xy_bool(u.u.i != 0);
    }
    if (u.tag == XY_FLOAT) {
        return xy_bool(u.u.f != 0.0);
    }
    xy_panic_str("无法转换为布尔值");
    return xy_bool(0);
}

XyVal xy_cast_char(XyVal v) {
    XyVal u = xy_unref(v);
    if (u.tag == XY_CHAR) {
        return u;
    }
    if (u.tag == XY_INT) {
        if (u.u.i < 0 || u.u.i > 0x10FFFF) {
            xy_panic_str("无效的字符码点");
        }
        return xy_char((uint32_t)u.u.i);
    }
    xy_panic_str("无法转换为字符");
    return xy_char(0);
}

XyVal xy_cast_str(XyVal v) {
    XiuyuStr s = xy_value_to_str(v);
    return xy_str_val_owned(xy_str_clone(s));
}

/* ── 值显示与格式化 ── */
void xy_fmt_value(XyBuf* b, XyVal v) {
    XyVal u = xy_unref(v);
    switch (u.tag) {
        case XY_UNIT:
            xy_buf_push_cstr(b, "()");
            break;
        case XY_INT:
            xy_buf_push_i64(b, u.u.i);
            break;
        case XY_FLOAT: {
            char tmp[64];
            snprintf(tmp, sizeof(tmp), "%.15g", u.u.f);
            xy_buf_push_cstr(b, tmp);
            break;
        }
        case XY_BOOL:
            xy_buf_push_cstr(b, u.u.b ? "真" : "假");
            break;
        case XY_CHAR: {
            char utf[4];
            int n = xy_utf8_encode(u.u.c, utf);
            xy_buf_push_bytes(b, utf, n);
            break;
        }
        case XY_STR:
            xy_buf_push_str(b, u.u.s);
            break;
        case XY_TUPLE: {
            int64_t i;
            xy_buf_push_char(b, '(');
            for (i = 0; i < u.u.tup->len; i++) {
                if (i > 0) {
                    xy_buf_push_cstr(b, ", ");
                }
                xy_fmt_value(b, u.u.tup->items[i]);
            }
            xy_buf_push_char(b, ')');
            break;
        }
        case XY_VEC: {
            int64_t i;
            xy_buf_push_char(b, '[');
            for (i = 0; i < u.u.v->len; i++) {
                if (i > 0) {
                    xy_buf_push_cstr(b, ", ");
                }
                xy_fmt_value(b, u.u.v->items[i]);
            }
            xy_buf_push_char(b, ']');
            break;
        }
        case XY_STRUCT: {
            XyFields* st = u.u.st;
            int64_t* order = st->len > 0 ? (int64_t*)xy_alloc((int64_t)(sizeof(int64_t) * (size_t)st->len)) : 0;
            int64_t i;
            int64_t j;
            xy_buf_push_cstr(b, st->type_name);
            xy_buf_push_cstr(b, " { ");
            for (i = 0; i < st->len; i++) {
                order[i] = i;
            }
            for (i = 0; i < st->len; i++) {
                for (j = i + 1; j < st->len; j++) {
                    if (strcmp(st->items[order[j]].name, st->items[order[i]].name) < 0) {
                        int64_t t = order[i];
                        order[i] = order[j];
                        order[j] = t;
                    }
                }
            }
            for (i = 0; i < st->len; i++) {
                int64_t idx = order[i];
                if (i > 0) {
                    xy_buf_push_cstr(b, ", ");
                }
                xy_buf_push_cstr(b, st->items[idx].name);
                xy_buf_push_cstr(b, ": ");
                xy_fmt_value(b, st->items[idx].value);
            }
            if (order) {
                free(order);
            }
            xy_buf_push_cstr(b, " }");
            break;
        }
        case XY_ENUM: {
            int64_t i;
            if (u.u.en->type_name && u.u.en->type_name[0]) {
                xy_buf_push_cstr(b, u.u.en->type_name);
                xy_buf_push_cstr(b, "::");
            }
            xy_buf_push_cstr(b, u.u.en->variant);
            if (u.u.en->len > 0) {
                xy_buf_push_char(b, '(');
                for (i = 0; i < u.u.en->len; i++) {
                    if (i > 0) {
                        xy_buf_push_cstr(b, ", ");
                    }
                    xy_fmt_value(b, u.u.en->fields[i]);
                }
                xy_buf_push_char(b, ')');
            }
            break;
        }
        case XY_RANGE: {
            xy_buf_push_i64(b, u.u.rng.start);
            xy_buf_push_cstr(b, u.u.rng.inclusive ? "..=" : "..");
            xy_buf_push_i64(b, u.u.rng.end);
            break;
        }
        case XY_CLOSURE:
            xy_buf_push_cstr(b, "<闭包>");
            break;
        default:
            xy_buf_push_cstr(b, "()");
            break;
    }
}

XiuyuStr xy_value_to_str(XyVal v) {
    XyBuf b;
    xy_buf_init(&b);
    xy_fmt_value(&b, v);
    return xy_buf_finish(&b);
}

XyVal xy_format_val(XyVal fmt, int64_t nargs, XyVal* args) {
    XiuyuStr tmpl = xy_value_to_str(fmt);
    XyBuf b;
    int64_t i = 0;
    int64_t argi = 0;
    xy_buf_init(&b);
    while (i < tmpl.len) {
        char c = tmpl.data[i];
        if (c == '{') {
            if (i + 1 < tmpl.len && tmpl.data[i + 1] == '{') {
                xy_buf_push_char(&b, '{');
                i += 2;
                continue;
            }
            {
                int64_t j = i + 1;
                int closed = 0;
                int64_t s0;
                int64_t s1;
                int debug = 0;
                int64_t k;
                XyVal a;
                while (j < tmpl.len) {
                    if (tmpl.data[j] == '}') {
                        closed = 1;
                        break;
                    }
                    j++;
                }
                if (!closed) {
                    xy_panic_str("格式化字符串中的 `{` 未闭合");
                }
                s0 = i + 1;
                s1 = j;
                while (s0 < s1 && (tmpl.data[s0] == ' ' || tmpl.data[s0] == '\t')) {
                    s0++;
                }
                while (s1 > s0 && (tmpl.data[s1 - 1] == ' ' || tmpl.data[s1 - 1] == '\t')) {
                    s1--;
                }
                if (s0 < s1 && tmpl.data[s0] == ':') {
                    for (k = s0 + 1; k < s1; k++) {
                        if (tmpl.data[k] == '?') {
                            debug = 1;
                        }
                    }
                }
                if (argi >= nargs) {
                    char tmp[256];
                    snprintf(tmp, sizeof(tmp), "格式化字符串需要更多参数：缺少第 %lld 个占位符对应的参数", (long long)(argi + 1));
                    xy_panic_str(tmp);
                }
                a = xy_unref(args[argi++]);
                if (debug && a.tag == XY_STR) {
                    XiuyuStr d = xy_str_debug(a.u.s);
                    xy_buf_push_str(&b, d);
                } else if (debug && a.tag == XY_CHAR) {
                    XiuyuStr d = xy_char_debug(a.u.c);
                    xy_buf_push_str(&b, d);
                } else {
                    xy_fmt_value(&b, a);
                }
                i = j + 1;
            }
        } else if (c == '}') {
            if (i + 1 < tmpl.len && tmpl.data[i + 1] == '}') {
                xy_buf_push_char(&b, '}');
                i += 2;
            } else {
                xy_panic_str("格式化字符串中存在不匹配的 `}`");
            }
        } else {
            xy_buf_push_char(&b, c);
            i++;
        }
    }
    return xy_str_val_owned(xy_buf_finish(&b));
}

XyVal xy_print_val(int newline, XyVal fmt, int64_t nargs, XyVal* args) {
    XyVal res = xy_format_val(fmt, nargs, args);
    XiuyuStr s = res.u.s;
    if (s.len > 0) {
        fwrite(s.data, 1, (size_t)s.len, stdout);
    }
    if (newline) {
        fputc('\n', stdout);
    }
    fflush(stdout);
    return xy_unit();
}

/* ── 断言与恐慌 ── */
XyVal xy_assert_val(XyVal cond, int has_msg, XyVal msg) {
    if (!xy_truthy(cond)) {
        if (has_msg) {
            XyBuf b;
            XiuyuStr m = xy_value_to_str(msg);
            xy_buf_init(&b);
            xy_buf_push_cstr(&b, "断言失败：");
            xy_buf_push_str(&b, m);
            xy_panic_str(b.data);
        } else {
            xy_panic_str("断言失败");
        }
    }
    return xy_unit();
}

XyVal xy_assert_eq_val(XyVal a, XyVal b) {
    if (!xy_values_equal(a, b)) {
        XyBuf buf;
        XiuyuStr sa = xy_value_to_str(a);
        XiuyuStr sb = xy_value_to_str(b);
        xy_buf_init(&buf);
        xy_buf_push_cstr(&buf, "断言相等失败：左侧为 `");
        xy_buf_push_str(&buf, sa);
        xy_buf_push_cstr(&buf, "`，右侧为 `");
        xy_buf_push_str(&buf, sb);
        xy_buf_push_cstr(&buf, "`");
        xy_panic_str(buf.data);
    }
    return xy_unit();
}

XyVal xy_panic_macro(int has_msg, XyVal msg) {
    if (has_msg) {
        XyBuf b;
        XiuyuStr m = xy_value_to_str(msg);
        xy_buf_init(&b);
        xy_buf_push_cstr(&b, "运行时恐慌: ");
        xy_buf_push_str(&b, m);
        xy_panic_str(b.data);
    } else {
        xy_panic_str("运行时恐慌: 显式触发恐慌");
    }
    return xy_unit();
}

void xy_panic_bind(XyVal v) {
    XyBuf b;
    XiuyuStr s = xy_value_to_str(v);
    xy_buf_init(&b);
    xy_buf_push_cstr(&b, "模式不匹配：无法将值 `");
    xy_buf_push_str(&b, s);
    xy_buf_push_cstr(&b, "` 绑定到该模式");
    xy_panic_str(b.data);
}

void xy_panic_match(XyVal v) {
    XyBuf b;
    XiuyuStr s = xy_value_to_str(v);
    xy_buf_init(&b);
    xy_buf_push_cstr(&b, "匹配表达式没有匹配到任何分支，被匹配值为 `");
    xy_buf_push_str(&b, s);
    xy_buf_push_cstr(&b, "`");
    xy_panic_str(b.data);
}

/* ── 字符串构造辅助 ── */
XyVal xy_string_from_value(XyVal v) {
    XiuyuStr s = xy_value_to_str(v);
    return xy_str_val_owned(xy_str_clone(s));
}

XyVal xy_string_repeat(XyVal v, int64_t n) {
    XiuyuStr s = xy_value_to_str(v);
    XyBuf b;
    int64_t i;
    if (n < 0 || n > 10000000) {
        xy_panic_str("`字串::重复` 的次数无效");
    }
    xy_buf_init(&b);
    for (i = 0; i < n; i++) {
        xy_buf_push_str(&b, s);
    }
    return xy_str_val_owned(xy_buf_finish(&b));
}

XyVal xy_str_split_val(XiuyuStr s, XiuyuStr sep) {
    XyVecData* v = xy_vec_data_new(4);
    XyVal r;
    if (sep.len == 0) {
        int64_t pos = 0;
        while (pos < s.len) {
            int64_t start = pos;
            (void)xy_utf8_decode(s.data, s.len, &pos);
            xy_vec_push_data(v, xy_str_val_owned(xy_str_clone(xy_str_from_len(s.data + start, pos - start))));
        }
    } else {
        int64_t i = 0;
        int64_t last = 0;
        while (i + sep.len <= s.len) {
            if (memcmp(s.data + i, sep.data, (size_t)sep.len) == 0) {
                xy_vec_push_data(v, xy_str_val_owned(xy_str_clone(xy_str_from_len(s.data + last, i - last))));
                i += sep.len;
                last = i;
            } else {
                i++;
            }
        }
        xy_vec_push_data(v, xy_str_val_owned(xy_str_clone(xy_str_from_len(s.data + last, s.len - last))));
    }
    memset(&r, 0, sizeof(r));
    r.tag = XY_VEC;
    r.u.v = v;
    return r;
}

/* ── Try 运算符辅助 ── */
int xy_try_kind(XyVal v) {
    XyVal u = xy_unref(v);
    if (u.tag == XY_ENUM) {
        if (strcmp(u.u.en->variant, "有") == 0 || strcmp(u.u.en->variant, "成功") == 0) {
            return 1;
        }
        if (strcmp(u.u.en->variant, "无") == 0 || strcmp(u.u.en->variant, "失败") == 0) {
            return -1;
        }
    }
    return 0;
}

/* ── 模式匹配辅助 ── */
int xy_pat_ident(XyVal v, const char* name, XyVal* out) {
    XyVal u = xy_unref(v);
    if (u.tag == XY_ENUM && u.u.en->len == 0 && strcmp(u.u.en->variant, name) == 0) {
        return 1;
    }
    *out = u;
    return 1;
}

int xy_pat_int(XyVal v, int64_t n) {
    XyVal u = xy_unref(v);
    return u.tag == XY_INT && u.u.i == n;
}

int xy_pat_bool(XyVal v, int b) {
    XyVal u = xy_unref(v);
    return u.tag == XY_BOOL && u.u.b == (b ? 1 : 0);
}

int xy_pat_char(XyVal v, uint32_t c) {
    XyVal u = xy_unref(v);
    return u.tag == XY_CHAR && u.u.c == c;
}

int xy_pat_str(XyVal v, const char* s) {
    XyVal u = xy_unref(v);
    return u.tag == XY_STR && xy_str_eq(u.u.s, xy_str_from(s));
}

int xy_pat_tuple(XyVal v, int64_t n) {
    XyVal u = xy_unref(v);
    return u.tag == XY_TUPLE && u.u.tup->len == n;
}

int xy_pat_variant(XyVal v, const char* name, int64_t n) {
    XyVal u = xy_unref(v);
    return u.tag == XY_ENUM && strcmp(u.u.en->variant, name) == 0 && u.u.en->len == n;
}

int xy_pat_range(XyVal v, XyVal lo, XyVal hi, int inclusive) {
    XyVal u = xy_unref(v);
    XyVal a = xy_unref(lo);
    XyVal b = xy_unref(hi);
    int c1;
    int c2;
    if (!((u.tag == XY_INT && a.tag == XY_INT && b.tag == XY_INT) ||
          (u.tag == XY_CHAR && a.tag == XY_CHAR && b.tag == XY_CHAR))) {
        return 0;
    }
    c1 = xy_compare(u, a);
    c2 = xy_compare(u, b);
    if (c1 < 0) {
        return 0;
    }
    return inclusive ? c2 <= 0 : c2 < 0;
}

int xy_pat_struct_head(XyVal v, const char* name) {
    XyVal u = xy_unref(v);
    if (u.tag == XY_STRUCT) {
        return strcmp(u.u.st->type_name, name) == 0;
    }
    if (u.tag == XY_ENUM) {
        return strcmp(u.u.en->variant, name) == 0;
    }
    return 0;
}

int xy_pattern_struct_field(XyVal v, const char* head, const char* field, int64_t enum_idx, XyVal* out) {
    XyVal u = xy_unref(v);
    if (u.tag == XY_STRUCT) {
        int64_t i;
        if (strcmp(u.u.st->type_name, head) != 0) {
            return 0;
        }
        for (i = 0; i < u.u.st->len; i++) {
            if (strcmp(u.u.st->items[i].name, field) == 0) {
                *out = u.u.st->items[i].value;
                return 1;
            }
        }
        return 0;
    }
    if (u.tag == XY_ENUM) {
        if (strcmp(u.u.en->variant, head) != 0) {
            return 0;
        }
        if (enum_idx < 0 || enum_idx >= u.u.en->len) {
            return 0;
        }
        *out = u.u.en->fields[enum_idx];
        return 1;
    }
    return 0;
}

/* ── 内建方法分派 ── */
typedef XyVal (*XyMethodFn)(XyVal self, int64_t nargs, XyVal* args);
typedef struct XyMethodEntry {
    const char* type_name;
    const char* method_name;
    XyMethodFn fn;
} XyMethodEntry;

static const XyMethodEntry* xy_method_table_ptr = 0;
static int64_t xy_method_table_len = 0;

void xy_set_method_table(const XyMethodEntry* t, int64_t n) {
    xy_method_table_ptr = t;
    xy_method_table_len = n;
}

const char* xy_type_name_ptr(XyVal* p) {
    if (p->tag == XY_STRUCT) {
        return p->u.st->type_name;
    }
    if (p->tag == XY_ENUM && p->u.en->type_name && p->u.en->type_name[0]) {
        return p->u.en->type_name;
    }
    return 0;
}

XyVal xy_builtin_method(XyVal* target, const char* name, int64_t nargs, XyVal* args) {
    if (target->tag == XY_STR) {
        XiuyuStr* s = &target->u.s;
        if (strcmp(name, "长度") == 0) {
            xy_check_nargs(name, nargs, 0);
            return xy_int(xy_str_len(*s));
        }
        if (strcmp(name, "字节长度") == 0 || strcmp(name, "字节长") == 0) {
            xy_check_nargs(name, nargs, 0);
            return xy_int(s->len);
        }
        if (strcmp(name, "按字节取") == 0) {
            int64_t idx;
            xy_check_nargs(name, nargs, 1);
            idx = xy_parse_i64_arg(args[0]);
            if (idx < 0 || idx >= s->len) {
                return xy_int(-1);
            }
            return xy_int((int64_t)(unsigned char)s->data[idx]);
        }
        if (strcmp(name, "切片") == 0) {
            int64_t start;
            int64_t end;
            xy_check_nargs(name, nargs, 2);
            start = xy_parse_i64_arg(args[0]);
            end = xy_parse_i64_arg(args[1]);
            return xy_str_val_owned(xy_str_slice_bytes(*s, start, end));
        }
        if (strcmp(name, "推入字节") == 0) {
            int64_t byte;
            xy_check_nargs(name, nargs, 1);
            byte = xy_parse_i64_arg(args[0]);
            xy_str_push_byte(s, byte);
            return xy_unit();
        }
        if (strcmp(name, "等于") == 0) {
            XyVal a;
            XiuyuStr other;
            xy_check_nargs(name, nargs, 1);
            a = xy_unref(args[0]);
            other = a.tag == XY_STR ? a.u.s : xy_value_to_str(a);
            return xy_bool(xy_str_eq(*s, other));
        }
        if (strcmp(name, "克隆") == 0) {
            xy_check_nargs(name, nargs, 0);
            return xy_str_val_owned(xy_str_clone(*s));
        }
        if (strcmp(name, "追加") == 0) {
            XyVal a;
            XiuyuStr add;
            xy_check_nargs(name, nargs, 1);
            a = xy_unref(args[0]);
            add = a.tag == XY_STR ? a.u.s : xy_value_to_str(a);
            xy_str_append(s, add);
            return xy_unit();
        }
        if (strcmp(name, "包含") == 0) {
            XyVal a;
            XiuyuStr sub;
            xy_check_nargs(name, nargs, 1);
            a = xy_unref(args[0]);
            sub = a.tag == XY_STR ? a.u.s : xy_value_to_str(a);
            return xy_bool(xy_str_contains(*s, sub));
        }
        if (strcmp(name, "为空") == 0) {
            xy_check_nargs(name, nargs, 0);
            return xy_bool(s->len == 0);
        }
        if (strcmp(name, "转大写") == 0) {
            xy_check_nargs(name, nargs, 0);
            return xy_str_val_owned(xy_str_upper(*s));
        }
        if (strcmp(name, "转小写") == 0) {
            xy_check_nargs(name, nargs, 0);
            return xy_str_val_owned(xy_str_lower(*s));
        }
        if (strcmp(name, "清空") == 0 || strcmp(name, "清除") == 0) {
            xy_check_nargs(name, nargs, 0);
            *s = xy_str_new();
            return xy_unit();
        }
        if (strcmp(name, "分割") == 0) {
            XyVal a;
            XiuyuStr sep;
            xy_check_nargs(name, nargs, 1);
            a = xy_unref(args[0]);
            sep = a.tag == XY_STR ? a.u.s : xy_value_to_str(a);
            return xy_str_split_val(*s, sep);
        }
        if (strcmp(name, "替换") == 0) {
            XyVal a;
            XyVal b;
            XiuyuStr from;
            XiuyuStr to;
            XiuyuStr ns;
            xy_check_nargs(name, nargs, 2);
            a = xy_unref(args[0]);
            b = xy_unref(args[1]);
            from = a.tag == XY_STR ? a.u.s : xy_value_to_str(a);
            to = b.tag == XY_STR ? b.u.s : xy_value_to_str(b);
            ns = xy_str_replace(*s, from, to);
            *s = ns;
            return xy_str_val_owned(xy_str_clone(ns));
        }
        if (strcmp(name, "转为整数") == 0 || strcmp(name, "解析整数") == 0) {
            int64_t out = 0;
            xy_check_nargs(name, nargs, 0);
            if (xy_parse_i64(*s, &out)) {
                return xy_ok(xy_int(out));
            }
            {
                XyBuf b;
                xy_buf_init(&b);
                xy_buf_push_cstr(&b, "无法解析为整数: ");
                xy_buf_push_str(&b, *s);
                return xy_err(xy_str_val_owned(xy_buf_finish(&b)));
            }
        }
        if (strcmp(name, "转为浮点数") == 0 || strcmp(name, "解析浮点数") == 0) {
            double out = 0.0;
            xy_check_nargs(name, nargs, 0);
            if (xy_parse_f64(*s, &out)) {
                return xy_ok(xy_float(out));
            }
            {
                XyBuf b;
                xy_buf_init(&b);
                xy_buf_push_cstr(&b, "无法解析为浮点数: ");
                xy_buf_push_str(&b, *s);
                return xy_err(xy_str_val_owned(xy_buf_finish(&b)));
            }
        }
        {
            char tmp[512];
            snprintf(tmp, sizeof(tmp), "类型 `字串` 上不存在方法 `%s`", name);
            xy_panic_str(tmp);
        }
        return xy_unit();
    }
    if (target->tag == XY_VEC) {
        XyVecData* v = target->u.v;
        if (strcmp(name, "推入") == 0) {
            xy_check_nargs(name, nargs, 1);
            xy_vec_push_data(v, xy_unref(args[0]));
            return xy_unit();
        }
        if (strcmp(name, "弹出") == 0) {
            xy_check_nargs(name, nargs, 0);
            if (v->len == 0) {
                return xy_none();
            }
            v->len--;
            return xy_some(v->items[v->len]);
        }
        if (strcmp(name, "长度") == 0) {
            xy_check_nargs(name, nargs, 0);
            return xy_int(v->len);
        }
        if (strcmp(name, "为空") == 0) {
            xy_check_nargs(name, nargs, 0);
            return xy_bool(v->len == 0);
        }
        if (strcmp(name, "获取") == 0) {
            int64_t idx;
            xy_check_nargs(name, nargs, 1);
            idx = xy_parse_i64_arg(args[0]);
            if (idx < 0 || idx >= v->len) {
                return xy_none();
            }
            return xy_some(xy_clone_value(v->items[idx]));
        }
        if (strcmp(name, "清空") == 0) {
            xy_check_nargs(name, nargs, 0);
            v->len = 0;
            return xy_unit();
        }
        if (strcmp(name, "移除") == 0) {
            int64_t idx;
            XyVal x;
            int64_t i;
            xy_check_nargs(name, nargs, 1);
            idx = xy_parse_i64_arg(args[0]);
            if (idx < 0 || idx >= v->len) {
                char tmp[160];
                snprintf(tmp, sizeof(tmp), "`移除` 下标越界：索引 %lld，向量长度 %lld", (long long)idx, (long long)v->len);
                xy_panic_str(tmp);
            }
            x = v->items[idx];
            for (i = idx; i + 1 < v->len; i++) {
                v->items[i] = v->items[i + 1];
            }
            v->len--;
            return x;
        }
        if (strcmp(name, "插入") == 0) {
            int64_t idx;
            int64_t i;
            XyVal val;
            xy_check_nargs(name, nargs, 2);
            idx = xy_parse_i64_arg(args[0]);
            val = xy_unref(args[1]);
            if (idx < 0 || idx > v->len) {
                char tmp[160];
                snprintf(tmp, sizeof(tmp), "`插入` 下标越界：索引 %lld，向量长度 %lld", (long long)idx, (long long)v->len);
                xy_panic_str(tmp);
            }
            xy_vec_push_data(v, xy_unit());
            for (i = v->len - 1; i > idx; i--) {
                v->items[i] = v->items[i - 1];
            }
            v->items[idx] = val;
            return xy_unit();
        }
        if (strcmp(name, "包含") == 0) {
            XyVal target_val;
            int64_t i;
            xy_check_nargs(name, nargs, 1);
            target_val = xy_unref(args[0]);
            for (i = 0; i < v->len; i++) {
                if (xy_values_equal(v->items[i], target_val)) {
                    return xy_bool(1);
                }
            }
            return xy_bool(0);
        }
        if (strcmp(name, "克隆") == 0) {
            xy_check_nargs(name, nargs, 0);
            return xy_clone_value(*target);
        }
        if (strcmp(name, "反转") == 0) {
            int64_t i;
            xy_check_nargs(name, nargs, 0);
            for (i = 0; i < v->len / 2; i++) {
                XyVal t = v->items[i];
                v->items[i] = v->items[v->len - 1 - i];
                v->items[v->len - 1 - i] = t;
            }
            return xy_unit();
        }
        if (strcmp(name, "排序") == 0) {
            int all_int = 1;
            int all_float = 1;
            int all_str = 1;
            int64_t i;
            int64_t j;
            xy_check_nargs(name, nargs, 0);
            for (i = 0; i < v->len; i++) {
                XyVal e = xy_unref(v->items[i]);
                if (e.tag != XY_INT) {
                    all_int = 0;
                }
                if (e.tag != XY_FLOAT) {
                    all_float = 0;
                }
                if (e.tag != XY_STR) {
                    all_str = 0;
                }
            }
            if (!all_int && !all_float && !all_str) {
                xy_panic_str("`排序` 仅支持元素全部为整数、浮点数或字串的向量");
            }
            for (i = 0; i < v->len; i++) {
                for (j = i + 1; j < v->len; j++) {
                    if (xy_compare(v->items[i], v->items[j]) > 0) {
                        XyVal t = v->items[i];
                        v->items[i] = v->items[j];
                        v->items[j] = t;
                    }
                }
            }
            return xy_unit();
        }
        if (strcmp(name, "首") == 0) {
            xy_check_nargs(name, nargs, 0);
            if (v->len == 0) {
                return xy_none();
            }
            return xy_some(xy_clone_value(v->items[0]));
        }
        if (strcmp(name, "尾") == 0) {
            xy_check_nargs(name, nargs, 0);
            if (v->len == 0) {
                return xy_none();
            }
            return xy_some(xy_clone_value(v->items[v->len - 1]));
        }
        if (strcmp(name, "连接") == 0) {
            XiuyuStr sep = xy_str_new();
            XyBuf b;
            int64_t i;
            if (nargs >= 1) {
                XyVal a = xy_unref(args[0]);
                sep = a.tag == XY_STR ? a.u.s : xy_value_to_str(a);
            }
            xy_buf_init(&b);
            for (i = 0; i < v->len; i++) {
                XiuyuStr item;
                if (i > 0) {
                    xy_buf_push_str(&b, sep);
                }
                item = xy_value_to_str(v->items[i]);
                xy_buf_push_str(&b, item);
            }
            return xy_str_val_owned(xy_buf_finish(&b));
        }
        {
            char tmp[512];
            snprintf(tmp, sizeof(tmp), "类型 `向量` 上不存在方法 `%s`", name);
            xy_panic_str(tmp);
        }
        return xy_unit();
    }
    if (target->tag == XY_ENUM) {
        XyEnumData* e = target->u.en;
        if (strcmp(name, "是有") == 0) {
            xy_check_nargs(name, nargs, 0);
            return xy_bool(strcmp(e->variant, "有") == 0);
        }
        if (strcmp(name, "是无") == 0) {
            xy_check_nargs(name, nargs, 0);
            return xy_bool(strcmp(e->variant, "无") == 0);
        }
        if (strcmp(name, "是成功") == 0) {
            xy_check_nargs(name, nargs, 0);
            return xy_bool(strcmp(e->variant, "成功") == 0);
        }
        if (strcmp(name, "是失败") == 0) {
            xy_check_nargs(name, nargs, 0);
            return xy_bool(strcmp(e->variant, "失败") == 0);
        }
        if (strcmp(name, "解包") == 0) {
            xy_check_nargs(name, nargs, 0);
            if (strcmp(e->variant, "有") == 0 || strcmp(e->variant, "成功") == 0) {
                return e->len > 0 ? e->fields[0] : xy_unit();
            }
            {
                char tmp[512];
                snprintf(tmp, sizeof(tmp), "尝试对 `%s` 调用 `解包()`，但它不包含值", e->variant);
                xy_panic_str(tmp);
            }
        }
        if (strcmp(name, "解包或") == 0) {
            xy_check_nargs(name, nargs, 1);
            if (strcmp(e->variant, "有") == 0 || strcmp(e->variant, "成功") == 0) {
                return e->len > 0 ? e->fields[0] : xy_unit();
            }
            return xy_unref(args[0]);
        }
        if (strcmp(name, "解包错") == 0) {
            xy_check_nargs(name, nargs, 0);
            if (strcmp(e->variant, "失败") == 0) {
                return e->len > 0 ? e->fields[0] : xy_unit();
            }
            {
                char tmp[512];
                snprintf(tmp, sizeof(tmp), "尝试对 `%s` 调用 `解包错()`，但它不是失败值", e->variant);
                xy_panic_str(tmp);
            }
        }
        if (strcmp(name, "克隆") == 0) {
            xy_check_nargs(name, nargs, 0);
            return xy_clone_value(*target);
        }
        {
            char tmp[512];
            snprintf(tmp, sizeof(tmp), "类型 `%s` 上不存在方法 `%s`", xy_type_label(target), name);
            xy_panic_str(tmp);
        }
        return xy_unit();
    }
    if (target->tag == XY_INT) {
        if (strcmp(name, "绝对值") == 0) {
            xy_check_nargs(name, nargs, 0);
            if (target->u.i == INT64_MIN) {
                return xy_int(INT64_MIN);
            }
            return xy_int(target->u.i < 0 ? -target->u.i : target->u.i);
        }
        if (strcmp(name, "转为字串") == 0 || strcmp(name, "转字串") == 0) {
            xy_check_nargs(name, nargs, 0);
            return xy_str_val_owned(xy_str_clone(xy_value_to_str(*target)));
        }
        if (strcmp(name, "克隆") == 0) {
            xy_check_nargs(name, nargs, 0);
            return xy_int(target->u.i);
        }
        {
            char tmp[512];
            snprintf(tmp, sizeof(tmp), "类型 `整数` 上不存在方法 `%s`", name);
            xy_panic_str(tmp);
        }
    }
    if (target->tag == XY_FLOAT) {
        if (strcmp(name, "绝对值") == 0) {
            xy_check_nargs(name, nargs, 0);
            return xy_float(target->u.f < 0.0 ? -target->u.f : target->u.f);
        }
        if (strcmp(name, "转为整数") == 0 || strcmp(name, "取整") == 0) {
            xy_check_nargs(name, nargs, 0);
            return xy_int((int64_t)target->u.f);
        }
        if (strcmp(name, "转为字串") == 0 || strcmp(name, "转字串") == 0) {
            xy_check_nargs(name, nargs, 0);
            return xy_str_val_owned(xy_str_clone(xy_value_to_str(*target)));
        }
        if (strcmp(name, "克隆") == 0) {
            xy_check_nargs(name, nargs, 0);
            return xy_float(target->u.f);
        }
        {
            char tmp[512];
            snprintf(tmp, sizeof(tmp), "类型 `浮点数` 上不存在方法 `%s`", name);
            xy_panic_str(tmp);
        }
    }
    if (target->tag == XY_BOOL) {
        if (strcmp(name, "克隆") == 0) {
            xy_check_nargs(name, nargs, 0);
            return xy_bool(target->u.b);
        }
        if (strcmp(name, "转为字串") == 0 || strcmp(name, "转字串") == 0) {
            xy_check_nargs(name, nargs, 0);
            return xy_str_val_static(target->u.b ? "真" : "假");
        }
        {
            char tmp[512];
            snprintf(tmp, sizeof(tmp), "类型 `布尔` 上不存在方法 `%s`", name);
            xy_panic_str(tmp);
        }
    }
    if (target->tag == XY_CHAR) {
        if (strcmp(name, "克隆") == 0) {
            xy_check_nargs(name, nargs, 0);
            return xy_char(target->u.c);
        }
        if (strcmp(name, "转为整数") == 0) {
            xy_check_nargs(name, nargs, 0);
            return xy_int((int64_t)target->u.c);
        }
        if (strcmp(name, "转为字串") == 0 || strcmp(name, "转字串") == 0) {
            xy_check_nargs(name, nargs, 0);
            return xy_str_val_owned(xy_char_to_str(target->u.c));
        }
        {
            char tmp[512];
            snprintf(tmp, sizeof(tmp), "类型 `字符` 上不存在方法 `%s`", name);
            xy_panic_str(tmp);
        }
    }
    if (target->tag == XY_TUPLE) {
        if (strcmp(name, "克隆") == 0) {
            xy_check_nargs(name, nargs, 0);
            return xy_clone_value(*target);
        }
        if (strcmp(name, "长度") == 0) {
            xy_check_nargs(name, nargs, 0);
            return xy_int(target->u.tup->len);
        }
        {
            char tmp[512];
            snprintf(tmp, sizeof(tmp), "类型 `元组` 上不存在方法 `%s`", name);
            xy_panic_str(tmp);
        }
    }
    if (target->tag == XY_STRUCT) {
        if (strcmp(name, "克隆") == 0) {
            xy_check_nargs(name, nargs, 0);
            return xy_clone_value(*target);
        }
        {
            char tmp[512];
            snprintf(tmp, sizeof(tmp), "类型 `%s` 上不存在方法 `%s`", target->u.st->type_name, name);
            xy_panic_str(tmp);
        }
    }
    if (target->tag == XY_RANGE) {
        if (strcmp(name, "克隆") == 0) {
            xy_check_nargs(name, nargs, 0);
            return *target;
        }
        if (strcmp(name, "长度") == 0) {
            int64_t s = target->u.rng.start;
            int64_t e = target->u.rng.end;
            int64_t n;
            xy_check_nargs(name, nargs, 0);
            if (target->u.rng.inclusive) {
                n = (e - s + 1);
            } else {
                n = (e - s);
            }
            if (n < 0) {
                n = 0;
            }
            return xy_int(n);
        }
        {
            char tmp[512];
            snprintf(tmp, sizeof(tmp), "类型 `范围` 上不存在方法 `%s`", name);
            xy_panic_str(tmp);
        }
    }
    if (target->tag == XY_UNIT) {
        if (strcmp(name, "克隆") == 0) {
            xy_check_nargs(name, nargs, 0);
            return xy_unit();
        }
        {
            char tmp[512];
            snprintf(tmp, sizeof(tmp), "类型 `空` 上不存在方法 `%s`", name);
            xy_panic_str(tmp);
        }
    }
    {
        char tmp[512];
        snprintf(tmp, sizeof(tmp), "类型 `%s` 上不存在方法 `%s`", xy_type_label(target), name);
        xy_panic_str(tmp);
    }
    return xy_unit();
}

XyVal xy_call_method(XyVal* cell, const char* name, int64_t nargs, XyVal* args) {
    XyVal* target = xy_deref(cell);
    const char* tname = xy_type_name_ptr(target);
    if (tname) {
        int64_t i;
        for (i = 0; i < xy_method_table_len; i++) {
            if (strcmp(xy_method_table_ptr[i].type_name, tname) == 0 &&
                strcmp(xy_method_table_ptr[i].method_name, name) == 0) {
                return xy_method_table_ptr[i].fn(*target, nargs, args);
            }
        }
    }
    return xy_builtin_method(target, name, nargs, args);
}

int64_t xy_parse_i64_arg(XyVal v) {
    XyVal u = xy_unref(v);
    if (u.tag != XY_INT) {
        xy_panic_str("期望整数参数");
    }
    return u.u.i;
}

/* ── 运行时全局内置函数（OS / 文件 / 进程 / 转换） ── */

static XiuyuStr xy_str_from_cstr_owned(const char* s, int64_t len) {
    XiuyuStr r = xy_str_alloc(len);
    if (len > 0 && s) {
        memcpy((void*)r.data, s, (size_t)len);
    }
    return r;
}

static XiuyuStr xy_arg_to_str(XyVal v) {
    XyVal u = xy_unref(v);
    if (u.tag == XY_STR) {
        return u.u.s;
    }
    return xy_value_to_str(u);
}

static XyVal xy_file_error_result(const char* prefix, XiuyuStr path) {
    XyBuf b;
    xy_buf_init(&b);
    xy_buf_push_cstr(&b, prefix);
    xy_buf_push_cstr(&b, " `");
    xy_buf_push_str(&b, path);
    xy_buf_push_cstr(&b, "`");
    return xy_err(xy_str_val_owned(xy_buf_finish(&b)));
}

/* ── 命令行参数捕获 ── */
static int64_t xy_saved_argc = 0;
static char** xy_saved_argv = 0;

static void xy_args_clear(void) {
    int64_t i;
    if (xy_saved_argv) {
        for (i = 0; i < xy_saved_argc; i++) {
            free(xy_saved_argv[i]);
        }
        free(xy_saved_argv);
    }
    xy_saved_argv = 0;
    xy_saved_argc = 0;
}

static void xy_args_set_owned(int64_t argc, char** argv) {
    xy_saved_argc = argc;
    xy_saved_argv = argv;
}

static void xy_args_set_from_bytes(int argc, char** argv) {
    char** list;
    int i;
    if (argc <= 0 || !argv) {
        list = (char**)xy_alloc((int64_t)sizeof(char*));
        xy_args_set_owned(0, list);
        return;
    }
    list = (char**)xy_alloc((int64_t)((size_t)argc * sizeof(char*)));
    for (i = 0; i < argc; i++) {
        const char* s = argv[i] ? argv[i] : "";
        size_t len = strlen(s);
        char* d = (char*)xy_alloc((int64_t)len + 1);
        memcpy(d, s, len + 1);
        list[i] = d;
    }
    xy_args_set_owned((int64_t)argc, list);
}

#ifdef _WIN32
static char* xy_wide_to_utf8_alloc(const wchar_t* w, int wlen, int64_t* out_len) {
    int n;
    char* out;
    if (wlen < 0) {
        return 0;
    }
    if (wlen == 0) {
        out = (char*)xy_alloc(1);
        out[0] = '\0';
        if (out_len) {
            *out_len = 0;
        }
        return out;
    }
    n = WideCharToMultiByte(CP_UTF8, 0, w, wlen, 0, 0, 0, 0);
    if (n <= 0) {
        return 0;
    }
    out = (char*)xy_alloc((int64_t)n + 1);
    if (WideCharToMultiByte(CP_UTF8, 0, w, wlen, out, n, 0, 0) <= 0) {
        free(out);
        return 0;
    }
    out[n] = '\0';
    if (out_len) {
        *out_len = (int64_t)n;
    }
    return out;
}

static void xy_args_set_from_wide(int wargc, LPWSTR* wargv) {
    char** list;
    int i;
    list = (char**)xy_alloc((int64_t)((wargc > 0 ? (size_t)wargc : 1u) * sizeof(char*)));
    for (i = 0; i < wargc; i++) {
        size_t wlen = wcslen(wargv[i]);
        int64_t n = 0;
        char* s;
        if (wlen > (size_t)INT_MAX) {
            s = 0;
        } else {
            s = xy_wide_to_utf8_alloc(wargv[i], (int)wlen, &n);
        }
        if (!s) {
            s = (char*)xy_alloc(1);
            s[0] = '\0';
        }
        list[i] = s;
    }
    xy_args_set_owned((int64_t)wargc, list);
}

static wchar_t* xy_utf8_to_wide_checked(XiuyuStr s, int* ok) {
    int n;
    wchar_t* w;
    *ok = 0;
    if (s.len < 0 || s.len > (int64_t)(INT_MAX / 2)) {
        return 0;
    }
    if (s.len > 0 && memchr(s.data, 0, (size_t)s.len) != 0) {
        return 0;
    }
    if (s.len == 0) {
        w = (wchar_t*)xy_alloc((int64_t)sizeof(wchar_t));
        w[0] = L'\0';
        *ok = 1;
        return w;
    }
    n = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, s.data, (int)s.len, 0, 0);
    if (n <= 0) {
        return 0;
    }
    w = (wchar_t*)xy_alloc((int64_t)(((size_t)n + 1u) * sizeof(wchar_t)));
    if (MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, s.data, (int)s.len, w, n) <= 0) {
        free(w);
        return 0;
    }
    w[n] = L'\0';
    *ok = 1;
    return w;
}
#else
static char* xy_str_to_cstr_checked(XiuyuStr s, int* ok) {
    char* p;
    *ok = 0;
    if (s.len < 0) {
        return 0;
    }
    if (s.len > 0 && memchr(s.data, 0, (size_t)s.len) != 0) {
        return 0;
    }
    p = (char*)xy_alloc(s.len + 1);
    if (s.len > 0) {
        memcpy(p, s.data, (size_t)s.len);
    }
    p[s.len] = '\0';
    *ok = 1;
    return p;
}
#endif

void xy_init_args(int argc, char** argv) {
    xy_args_clear();
#ifdef _WIN32
    {
        int wargc = 0;
        LPWSTR* wargv = CommandLineToArgvW(GetCommandLineW(), &wargc);
        if (wargv) {
            int use_wide = 0;
            if (wargc > 0 && argc == wargc && argv && argv[0]) {
                char* w0u8 = xy_wide_to_utf8_alloc(wargv[0], (int)wcslen(wargv[0]), 0);
                if (w0u8 && strcmp(w0u8, argv[0]) == 0) {
                    use_wide = 1;
                }
                if (w0u8) {
                    free(w0u8);
                }
                if (!use_wide) {
                    int need = WideCharToMultiByte(CP_ACP, 0, wargv[0], -1, 0, 0, 0, 0);
                    if (need > 0) {
                        char* tmp = (char*)xy_alloc((int64_t)need);
                        if (WideCharToMultiByte(CP_ACP, 0, wargv[0], -1, tmp, need, 0, 0) > 0 &&
                            strcmp(tmp, argv[0]) == 0) {
                            use_wide = 1;
                        }
                        free(tmp);
                    }
                }
            }
            if (use_wide) {
                xy_args_set_from_wide(wargc, wargv);
                LocalFree(wargv);
                return;
            }
            LocalFree(wargv);
        }
    }
#endif
    xy_args_set_from_bytes(argc, argv);
}

static XyVal xy_rt_read_file_impl(XiuyuStr path) {
    FILE* f = 0;
#ifdef _WIN32
    {
        int ok = 0;
        wchar_t* wpath = xy_utf8_to_wide_checked(path, &ok);
        if (!wpath) {
            return xy_file_error_result("文件路径无效：", path);
        }
        f = _wfopen(wpath, L"rb");
        free(wpath);
    }
#else
    {
        int ok = 0;
        char* cpath = xy_str_to_cstr_checked(path, &ok);
        if (!cpath) {
            return xy_file_error_result("文件路径无效：", path);
        }
        f = fopen(cpath, "rb");
        free(cpath);
    }
#endif
    if (!f) {
        return xy_file_error_result("无法打开文件：", path);
    }
    {
        int64_t cap = 4096;
        int64_t len = 0;
        char* buf = (char*)xy_alloc(cap);
        for (;;) {
            size_t want;
            size_t got;
            if (len + 1 >= cap) {
                int64_t newcap;
                if (cap > INT64_MAX / 2) {
                    fclose(f);
                    free(buf);
                    return xy_file_error_result("文件过大：", path);
                }
                newcap = cap * 2;
                buf = (char*)xy_realloc(buf, newcap);
                cap = newcap;
            }
            want = (size_t)(cap - len - 1);
            got = fread(buf + len, 1, want, f);
            len += (int64_t)got;
            if (got < want) {
                if (ferror(f)) {
                    fclose(f);
                    free(buf);
                    return xy_file_error_result("读取文件失败：", path);
                }
                break;
            }
        }
        if (fclose(f) != 0) {
            free(buf);
            return xy_file_error_result("关闭文件失败：", path);
        }
        if (!xy_utf8_validate(buf, len)) {
            free(buf);
            return xy_file_error_result("文件不是有效的 UTF-8：", path);
        }
        buf[len] = '\0';
        {
            XiuyuStr s;
            s.data = buf;
            s.len = len;
            s.cap = cap;
            s.owned = 1;
            return xy_ok(xy_str_val_owned(s));
        }
    }
}

static XyVal xy_rt_write_file_impl(XiuyuStr path, XiuyuStr content) {
    FILE* f = 0;
#ifdef _WIN32
    {
        int ok = 0;
        wchar_t* wpath = xy_utf8_to_wide_checked(path, &ok);
        if (!wpath) {
            return xy_file_error_result("文件路径无效：", path);
        }
        f = _wfopen(wpath, L"wb");
        free(wpath);
    }
#else
    {
        int ok = 0;
        char* cpath = xy_str_to_cstr_checked(path, &ok);
        if (!cpath) {
            return xy_file_error_result("文件路径无效：", path);
        }
        f = fopen(cpath, "wb");
        free(cpath);
    }
#endif
    if (!f) {
        return xy_file_error_result("无法打开文件进行写入：", path);
    }
    if (content.len > 0) {
        size_t written = fwrite(content.data, 1, (size_t)content.len, f);
        if (written != (size_t)content.len) {
            fclose(f);
            return xy_file_error_result("写入文件失败：", path);
        }
    }
    if (fclose(f) != 0) {
        return xy_file_error_result("关闭文件失败：", path);
    }
    return xy_ok(xy_unit());
}

#ifdef _WIN32
typedef struct {
    wchar_t* data;
    int64_t len;
    int64_t cap;
} XyWBuf;

static void xy_wbuf_init(XyWBuf* b) {
    b->cap = 256;
    b->len = 0;
    b->data = (wchar_t*)xy_alloc((int64_t)((size_t)b->cap * sizeof(wchar_t)));
    b->data[0] = L'\0';
}

static void xy_wbuf_reserve(XyWBuf* b, int64_t extra) {
    int64_t need;
    int64_t nc;
    if (extra <= 0) {
        return;
    }
    if (b->len < 0 || extra > INT64_MAX - b->len - 1) {
        xy_panic_str("命令行过长");
    }
    need = b->len + extra + 1;
    if (need <= b->cap) {
        return;
    }
    nc = b->cap;
    while (nc < need) {
        if (nc > INT64_MAX / 2) {
            nc = need;
            break;
        }
        nc *= 2;
    }
    if (nc > (int64_t)(INT64_MAX / (int64_t)sizeof(wchar_t))) {
        xy_panic_str("命令行过长");
    }
    b->data = (wchar_t*)xy_realloc(b->data, nc * (int64_t)sizeof(wchar_t));
    b->cap = nc;
}

static void xy_wbuf_push_n(XyWBuf* b, const wchar_t* s, int64_t n) {
    xy_wbuf_reserve(b, n);
    if (n > 0) {
        memcpy(b->data + b->len, s, (size_t)n * sizeof(wchar_t));
    }
    b->len += n;
    b->data[b->len] = L'\0';
}

static void xy_wbuf_push_ch(XyWBuf* b, wchar_t c) {
    xy_wbuf_reserve(b, 1);
    b->data[b->len++] = c;
    b->data[b->len] = L'\0';
}

/* 按 Windows C 运行时命令行解析规则引用单个参数（直接传参，不经过 shell）。 */
static void xy_wbuf_quote_arg(XyWBuf* b, const wchar_t* arg, int64_t len) {
    int64_t i;
    int64_t backslashes = 0;
    int need_quote = (len == 0);
    if (!need_quote) {
        for (i = 0; i < len; i++) {
            wchar_t c = arg[i];
            if (c == L' ' || c == L'\t' || c == L'\n' || c == L'\r' || c == L'\v' || c == L'"') {
                need_quote = 1;
                break;
            }
        }
    }
    if (!need_quote) {
        xy_wbuf_push_n(b, arg, len);
        return;
    }
    xy_wbuf_push_ch(b, L'"');
    for (i = 0; i < len; i++) {
        wchar_t c = arg[i];
        if (c == L'\\') {
            backslashes++;
        } else if (c == L'"') {
            int64_t k;
            for (k = 0; k < backslashes * 2 + 1; k++) {
                xy_wbuf_push_ch(b, L'\\');
            }
            xy_wbuf_push_ch(b, L'"');
            backslashes = 0;
        } else {
            int64_t k;
            for (k = 0; k < backslashes; k++) {
                xy_wbuf_push_ch(b, L'\\');
            }
            backslashes = 0;
            xy_wbuf_push_ch(b, c);
        }
    }
    {
        int64_t k;
        for (k = 0; k < backslashes * 2; k++) {
            xy_wbuf_push_ch(b, L'\\');
        }
    }
    xy_wbuf_push_ch(b, L'"');
}

static int64_t xy_rt_run_command_win(XiuyuStr prog, XyVal vec) {
    int ok = 0;
    wchar_t* wprog;
    int64_t wplen;
    XyWBuf wb;
    int64_t i;
    STARTUPINFOW si;
    PROCESS_INFORMATION pi;
    BOOL created;
    DWORD code = 0;
    int has_sep = 0;
    wprog = xy_utf8_to_wide_checked(prog, &ok);
    if (!wprog) {
        return -1;
    }
    wplen = (int64_t)wcslen(wprog);
    for (i = 0; i < wplen; i++) {
        if (wprog[i] == L'/' || wprog[i] == L'\\') {
            has_sep = 1;
            break;
        }
    }
    xy_wbuf_init(&wb);
    xy_wbuf_quote_arg(&wb, wprog, wplen);
    for (i = 0; i < vec.u.v->len; i++) {
        XiuyuStr a = xy_arg_to_str(vec.u.v->items[i]);
        wchar_t* wa;
        int64_t walen;
        wa = xy_utf8_to_wide_checked(a, &ok);
        if (!wa) {
            free(wb.data);
            free(wprog);
            return -1;
        }
        walen = (int64_t)wcslen(wa);
        xy_wbuf_push_ch(&wb, L' ');
        xy_wbuf_quote_arg(&wb, wa, walen);
        free(wa);
    }
    memset(&si, 0, sizeof(si));
    si.cb = (DWORD)sizeof(si);
    memset(&pi, 0, sizeof(pi));
    /* 含路径分隔符时显式指定应用路径（兼容正斜杠与空格路径）；
     * 仅文件名时留空，让系统按 PATH 搜索。 */
    created = CreateProcessW(has_sep ? wprog : 0, wb.data, 0, 0, TRUE, 0, 0, 0, &si, &pi);
    free(wb.data);
    free(wprog);
    if (!created) {
        return -1;
    }
    CloseHandle(pi.hThread);
    if (WaitForSingleObject(pi.hProcess, INFINITE) != WAIT_OBJECT_0) {
        CloseHandle(pi.hProcess);
        return -1;
    }
    if (!GetExitCodeProcess(pi.hProcess, &code)) {
        CloseHandle(pi.hProcess);
        return -1;
    }
    CloseHandle(pi.hProcess);
    return (int64_t)(int32_t)code;
}
#else
static int64_t xy_rt_run_command_posix(XiuyuStr prog, XyVal vec) {
    int64_t n = vec.u.v->len;
    int64_t i;
    char** argv;
    int fds[2];
    pid_t pid;
    int have = 0;
    int status = 0;
    int exec_err = 0;
    int ok = 0;
    char* p0;
    argv = (char**)xy_alloc((int64_t)(((size_t)n + 2u) * sizeof(char*)));
    p0 = xy_str_to_cstr_checked(prog, &ok);
    if (!p0) {
        free(argv);
        return -1;
    }
    argv[0] = p0;
    for (i = 0; i < n; i++) {
        XiuyuStr a = xy_arg_to_str(vec.u.v->items[i]);
        char* c = xy_str_to_cstr_checked(a, &ok);
        if (!c) {
            int64_t k;
            for (k = 0; k <= i; k++) {
                free(argv[k]);
            }
            free(argv);
            return -1;
        }
        argv[i + 1] = c;
    }
    argv[n + 1] = 0;
    if (pipe(fds) != 0) {
        for (i = 0; i <= n; i++) {
            free(argv[i]);
        }
        free(argv);
        return -1;
    }
    (void)fcntl(fds[1], F_SETFD, FD_CLOEXEC);
    pid = fork();
    if (pid < 0) {
        close(fds[0]);
        close(fds[1]);
        for (i = 0; i <= n; i++) {
            free(argv[i]);
        }
        free(argv);
        return -1;
    }
    if (pid == 0) {
        close(fds[0]);
        execvp(argv[0], argv);
        {
            int e = errno;
            ssize_t w = write(fds[1], &e, sizeof(e));
            (void)w;
        }
        _exit(127);
    }
    close(fds[1]);
    while (have < (int)sizeof(int)) {
        ssize_t r = read(fds[0], ((char*)&exec_err) + have, sizeof(int) - (size_t)have);
        if (r < 0) {
            if (errno == EINTR) {
                continue;
            }
            break;
        }
        if (r == 0) {
            break;
        }
        have += (int)r;
    }
    close(fds[0]);
    for (i = 0; i <= n; i++) {
        free(argv[i]);
    }
    free(argv);
    while (waitpid(pid, &status, 0) < 0) {
        if (errno == EINTR) {
            continue;
        }
        return -1;
    }
    if (have == (int)sizeof(int)) {
        return -1;
    }
    if (WIFEXITED(status)) {
        return (int64_t)WEXITSTATUS(status);
    }
    return -1;
}
#endif

XyVal xy_builtin_fn(const char* name, int64_t nargs, XyVal* args) {
    if (name && strncmp(name, "标准::", strlen("标准::")) == 0) {
        name += strlen("标准::");
    }
    if (!name) {
        xy_panic_str("内置函数名称为空");
    }
    if (strcmp(name, "命令行参数") == 0) {
        XyVecData* v;
        XyVal r;
        int64_t i;
        xy_check_nargs(name, nargs, 0);
        v = xy_vec_data_new(xy_saved_argc > 0 ? xy_saved_argc : 4);
        for (i = 0; i < xy_saved_argc; i++) {
            const char* s = xy_saved_argv[i] ? xy_saved_argv[i] : "";
            int64_t len = (int64_t)strlen(s);
            xy_vec_push_data(v, xy_str_val_owned(xy_str_from_cstr_owned(s, len)));
        }
        memset(&r, 0, sizeof(r));
        r.tag = XY_VEC;
        r.u.v = v;
        return r;
    }
    if (strcmp(name, "读文件") == 0) {
        XiuyuStr path;
        xy_check_nargs(name, nargs, 1);
        path = xy_arg_to_str(args[0]);
        return xy_rt_read_file_impl(path);
    }
    if (strcmp(name, "写文件") == 0) {
        XiuyuStr path;
        XiuyuStr content;
        xy_check_nargs(name, nargs, 2);
        path = xy_arg_to_str(args[0]);
        content = xy_arg_to_str(args[1]);
        return xy_rt_write_file_impl(path, content);
    }
    if (strcmp(name, "调用命令") == 0) {
        XyVal prog;
        XyVal argv_val;
        XiuyuStr prog_s;
        xy_check_nargs(name, nargs, 2);
        prog = xy_unref(args[0]);
        argv_val = xy_unref(args[1]);
        if (argv_val.tag != XY_VEC) {
            xy_panic_str("`调用命令` 的第二个参数必须是字串向量");
        }
        prog_s = prog.tag == XY_STR ? prog.u.s : xy_value_to_str(prog);
#ifdef _WIN32
        return xy_int(xy_rt_run_command_win(prog_s, argv_val));
#else
        return xy_int(xy_rt_run_command_posix(prog_s, argv_val));
#endif
    }
    if (strcmp(name, "退出") == 0) {
        int64_t code;
        xy_check_nargs(name, nargs, 1);
        code = xy_parse_i64_arg(args[0]);
        fflush(stdout);
        fflush(stderr);
        exit((int)code);
        return xy_unit();
    }
    if (strcmp(name, "整64转字串") == 0) {
        int64_t value;
        char tmp[32];
        int n;
        xy_check_nargs(name, nargs, 1);
        value = xy_parse_i64_arg(args[0]);
        n = snprintf(tmp, sizeof(tmp), "%lld", (long long)value);
        if (n < 0) {
            n = 0;
        }
        return xy_str_val_owned(xy_str_from_cstr_owned(tmp, (int64_t)n));
    }
    if (strcmp(name, "字串转整64") == 0) {
        XiuyuStr text;
        int64_t out = 0;
        xy_check_nargs(name, nargs, 1);
        text = xy_arg_to_str(args[0]);
        if (!xy_parse_i64(text, &out)) {
            out = 0;
        }
        return xy_int(out);
    }
    {
        XyBuf b;
        xy_buf_init(&b);
        xy_buf_push_cstr(&b, "未知的内置函数 `");
        xy_buf_push_cstr(&b, name);
        xy_buf_push_cstr(&b, "`");
        xy_panic_str(b.data);
    }
    return xy_unit();
}
