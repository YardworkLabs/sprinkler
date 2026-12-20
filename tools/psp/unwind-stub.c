#include <stdint.h>
#include <stdlib.h>

#define _URC_END_OF_STACK 5

struct _Unwind_Context;
struct _Unwind_Exception;
typedef int (*_Unwind_Trace_Fn)(struct _Unwind_Context *, void *);
int _Unwind_Backtrace(_Unwind_Trace_Fn fn, void *arg) { return _URC_END_OF_STACK; }
int _Unwind_RaiseException(struct _Unwind_Exception *e) { return _URC_END_OF_STACK; }
void _Unwind_Resume(struct _Unwind_Exception *e) { abort(); }
void _Unwind_DeleteException(struct _Unwind_Exception *e) {}
uintptr_t _Unwind_GetIP(struct _Unwind_Context *c) { return 0; }
uintptr_t _Unwind_GetIPInfo(struct _Unwind_Context *c, int *before) { *before = 0; return 0; }
uintptr_t _Unwind_GetCFA(struct _Unwind_Context *c) { return 0; }
uintptr_t _Unwind_GetGR(struct _Unwind_Context *c, int reg) { return 0; }
void _Unwind_SetGR(struct _Unwind_Context *c, int reg, uintptr_t v) {}
void _Unwind_SetIP(struct _Unwind_Context *c, uintptr_t v) {}
void *_Unwind_GetLanguageSpecificData(struct _Unwind_Context *c) { return 0; }
uintptr_t _Unwind_GetRegionStart(struct _Unwind_Context *c) { return 0; }
uintptr_t _Unwind_GetTextRelBase(struct _Unwind_Context *c) { return 0; }
uintptr_t _Unwind_GetDataRelBase(struct _Unwind_Context *c) { return 0; }
void *_Unwind_FindEnclosingFunction(void *pc) { return 0; }