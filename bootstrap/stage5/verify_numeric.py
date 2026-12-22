#!/usr/bin/env python3
"""Compare two installed, independent compilers using native binaries outside the source tree.

verify_numeric.py STAGE5_ROOT --ku PATH_TO_DEV_CLI
Use --group control for control flow or --group edge for regressions in
float display, division by zero and widened integer negation.
"""

import argparse
from pathlib import Path
import subprocess
import tempfile

# Never edit or shorten the reference corpus to accommodate the bootstrap.
ORIGINAL_NAMES = ('plusfunview', 'union_local', 'union_pass', 'union_view', 'union_multi', 'numprint', 'nullmix', 'roundtrip', 'tostr', 'num', 'addx', 'holdx', 'sumlt', 'sumdiv', 'retfloat', 'letfloat', 'divfloat', 'fltcontext', 'varcomp', 'dynid', 'sumcopy', 'cascade', 'nummixtry', 'inferredreassign', 'typedreassign', 'vary')

def originals(fixtures):
    wanted = set(ORIGINAL_NAMES)
    for line in fixtures.read_text(encoding="utf-8").splitlines():
        name, expected, source = line.split("\t", 2)
        if name in wanted:
            yield name, expected.replace("\\n","\n")+"\n", source
            wanted.remove(name)
    if wanted:
        raise ValueError(f"missing numeric cases: {sorted(wanted)}")


SIMPLE = [
    ("boolean_union", "true\nfalse\n", "x:bool|int=true println(x==true) x=2 println(x==true)"),
    ("widen_bool", "3\ntrue\n", "x:int|bool=3 y:float|bool|int=x println(y) println(y==x)"),
    ("pass_bool", "false\n5\n", "fn lift(x:int|bool):float|bool|int{return x} fn main(){println(lift(false)) println(lift(5))}"),
    ("duplicate_type", "1\n", "x:int|int=1 println(x)"),
    ("mutable_mixed", "6\n", "Rate_1=3.0 Rate_1*=2.0 println(Rate_1)"),
    ("signed_zero", "0\n-0\ntrue\n", "println(0.0) println(-0.0) println(0.0==-0.0)"),
    ("print", "3.5-03\n", "print(3.5) print(-0.0) println(7/2)"),
    ("mixed_div", "2\n2.5\n2.5\n-2\n", "println(5/2) println(5.0/2) println(5/2.0) println(-5/2)"),
    ("float_math", "7.5\n", "x:float=2.5 y:float=(x+1.5)*2-0.5 println(y)"),
    ("mixed_cmp", "true\ntrue\ntrue\ntrue\n", "println(1<2.0) println(1.0<=1) println(2>=2.0) println(3.0>2)"),
    ("tag_equal", "false\ntrue\ntrue\n", "x:int|float=5.0 println(x==5) println(x!=5) println(x==5.0)"),
    ("union_reverse", "true\ntrue\n", "x:int|float=5 y:float|int=5 println(x==y) println(y==x)"),
    ("mixed_large", "true\ntrue\nfalse\n", "x:int|float=9007199254740993 y:int|float=9007199254740992.0 println(x<=y) println(y>=x) println(x==y)"),
    ("typed_tag", "false\n3\n3.5\n", "x:int|float=5 y:float=x+2 println(y==7.0) println(y/2) println(y/2.0)"),
    ("reassign", "2.5\n1\n", "v:int|float=3 v=2.5 println(v) v=6 println(v/4)"),
    ("mixed_update", "2\n1\n", "x:int|float=5 x-=1 x*=2 x/=3 println(x) x/=2.0 println(x)"),
    ("union_format", "0.1\n0.3333333333333333\n0.000001\n", "x:int|float=0.1 println(x) x=1.0/3.0 println(x) x=0.000001 println(x)"),
]

REJECT = {
    'not_float': 'println(!1.5)',
    'not_union': 'x:int|float=2.5 println(!x)',
    'not_nullable': 'x:bool|null=true println(!x)',
    'or_float': 'println(true || 1.5)',
    'and_union': 'x:int|float=2.5 println(false && x)',
    'nonnull_alias': 'fn f(x:float|null):bool{yes:bool=x!=null return yes && x>0.0} fn main(){println(f(1.5))}',
    'nullable_wrong_and': 'x:float|null=1.5 println(x==null && x>0.0)',
    'nullable_wrong_or': 'x:float|null=null println(x!=null || x>0.0)',
    'branch_or': 'fn f(x:float|null){if(false || x!=null){println(x+1.0)}} fn main(){f(null) f(1.5)}',
    'assign_result': 'x:float|null=1.0 y=x!=null && x>0.0 if(y){println(x+1.0)}',
    'no_leak': 'fn f(x:float|null){println(x!=null && x>0.0) println(x+1.0)} fn main(){f(1.5)}',
    'branch_early_and': 'fn f(x:float|null):float{if(x!=null && x>0.0){return x} return x+1.0} fn main(){println(f(0.5))}',
    'view_compound': 'fn Read(&x:int|float):int|float{x+=1 return x} fn main(){println(Read(7))}',
    'view_mutable': 'fn Read(&x:float):float{x=1.0 return x} fn main(){println(Read(1.5))}',
    'view_floatint': 'fn Read(&x:float):float{return x} fn main(){v=1 println(Read(v))}',

    "nullable_write_update": "x:int|null=1 if(x!=null){x+=1 println(x+1)}",
    "nullable_math": "x:float|null=2.0 println(x+1)",
    "nullable_invalidated": "x:float|null=2.0 if(x!=null){x=null println(x+2.0)}",
    "nullable_join": "x:float|null=2.0 if(x!=null){if(true){x=null} println(x+2.0)}",
    "nullable_equal": "x:float=1.0 println(x==null)",
    "nullable_narrow": "x:float|null=null y:float=x println(y)",
    "nullable_member": "x:int|float=1 x=null",
    "scope_leak": "if(true){y=1.0} println(y)",
    "scope_else": "if(false){t=1.0}else{println(t)}",
    "scope_redeclare": "if(true){v:float=1.0 v:float=2.0}",
    "boolean_order": "x:int|bool=2 println(x<2)",
    "boolean_sum": "x:bool|int=true println(x+1.0)",
    "boolean_narrow": "x:int|bool=true y:int=x println(y)",
    "boolean_equal": "x:bool|int=true println(true==x)",
    "constant_write": "RATE_1:float=1.5 RATE_1=2.0 println(RATE_1)",
    "constant_update": "PI=3.0 PI*=2.0 println(PI)",
    "declared_union": "fn g(x:int):int|bool{return x} fn main(){println(g(1)+1.0)}",
    "reserved_local": "__ku_tmp:float=1.0 println(__ku_tmp)",
    "reserved_arg": "fn echo(__ku_a:float):float{return __ku_a} fn main(){println(echo(1.0))}",
    "reserved_fn": "fn __ku_fake():float{return 1.0} fn main(){println(__ku_fake())}",
    "int_float": "x:float=5 println(x)",
    "float_int": "x:int=5.5 println(x)",
    "union_float": "x:int|float=5.0 y:float=x println(y)",
    "union_int": "x:int|float=5 y:int=x println(y)",
    "union_sum_int": "x:int|float=5 y:int=x+1 println(y)",
    "mixed_equal": "println(2==2.0)",
    "reverse_equal": "x:int|float=5 println(5==x)",
    "remainder_union": "x:int|float=5 println(x%2)",
    "negative_union": "x:int|float=5 println(-x)",
    "update_int": "x:int=5 x+=1.5 println(x)",
    "arg_int_float": "fn g(x:float):float{return x/2} fn main(){println(g(5))}",
    "arg_union_float": "fn g(x:float):float{return x/2} fn main(){x:int|float=5 println(g(x))}",
    "arg_union_int": "fn g(x:int):int{return x/2} fn main(){x:int|float=5 println(g(x))}",
    "return_raw_float": "fn g(x:int):float{return x} fn main(){println(g(5)/2)}",
    "return_union_float": "fn g(x:int|float):float{return x} fn main(){println(g(5)/2)}",
    "return_union_int": "fn g(x:int|float):int{return x} fn main(){println(g(5)/2)}",
}
FAULT = [
    ('trap_float_union', 'division by zero', 'x:int|float=0.0 println(x!=0 && 1/x>0.0)'),
    ('trap_or', 'division by zero', 'x:float=0.0 println(x!=0.0 || 1/x>0.0)'),
    ('trap_and', 'division by zero', 'x:float=0.0 println(x==0.0 && 1/x>0.0)'),
    ('trap_lhs', 'division by zero', 'println(1.0/0.0>1.0 || true)'),

    ("union_zero", "division by zero", "x:int|float=0.0 println(1/x)"),
    ("union_integer_zero", "division by zero", "x:int|float=1 y:int|float=0 println(x/y)"),
    ("sum_overflow", "integer overflow", "x:int|float=9223372036854775807 println(x+1)"),
    ("sub_overflow", "integer overflow", "x:int|float=-9223372036854775807-1 println(x-1)"),
    ("mul_overflow", "integer overflow", "x:int|float=9223372036854775807 println(x*2)"),
    ("div_overflow", "integer overflow", "x:int|float=-9223372036854775807-1 println(x/-1)"),
]
CONTROL = [
    # A conditional RHS must type-check even when it would not run.
    ('precedence', 'true\ntrue\ntrue\nfalse\n', 'println(!(1.0<0.0)) println(!!(0.0==0.0)) println(true || false && false) println((true || false) && false)'),
    ('tag', 'true\ntrue\nfalse\n', 'x:int|float=5.0 println(x==5 || x==5.0) println(!(x==5) && x>4.0) x=5 println(!(x==5) && x>4.0)'),
    ('order', '1\nfalse\n3\ntrue\n5\n6\nfalse\n7\n8\ntrue\n', 'fn mark(i:int,b:bool):bool{println(i) return b} fn main(){x:float=1.0 println(mark(1,x<0.0)&&mark(2,true)) println(mark(3,x>0.0)||mark(4,false)) println(mark(5,true)&&mark(6,false)) println(mark(7,false)||mark(8,true))}'),
    ('nested', '1\n3\n4\ntrue\n5\ntrue\n', 'fn mark(i:int,b:bool):bool{println(i) return b} fn main(){x:int|float=1.5 println(mark(1,x<0.0) && mark(2,true) || mark(3,x>0.0) && !mark(4,false)) println(mark(5,x>0.0) || mark(6,false) && mark(7,true))}'),
    ('skip_float', 'false\ntrue\n', 'x:float=0.0 println(x!=0.0 && 1.0/x>0.0) println(x==0.0 || 1.0/x>0.0)'),
    ('skip_int_union', 'false\n', 'x:int|float=0 println(x!=0 && 1/x>0.0)'),
    ('skip_union', 'false\nfalse\ntrue\n', 'fn f(x:int|float):bool{return x!=0 && x!=0.0 && 1/x>0.0} fn main(){println(f(0)) println(f(0.0)) println(f(0.5))}'),
    ('short_overflow', 'true\n', 'println(1.0>0.0 || 9223372036854775807+1>0)'),
    ('nullable_and', 'false\ntrue\nfalse\n', 'fn f(x:float|null):bool{return x!=null && x>0.0} fn main(){println(f(null)) println(f(1.5)) println(f(-1.0))}'),
    ('nullable_or', 'true\ntrue\nfalse\n', 'fn f(x:float|null):bool{return x==null || x>0.0} fn main(){println(f(null)) println(f(1.5)) println(f(-1.0))}'),
    ('nullable_not', 'false\ntrue\n', 'fn f(x:float|null):bool{return !(x==null) && x>0.0} fn main(){println(f(null)) println(f(1.5))}'),
    ('nullable_not_or', 'true\ntrue\n', 'fn f(x:float|null):bool{return !(x!=null) || x>0.0} fn main(){println(f(null)) println(f(1.5))}'),
    ('nullable_chain', 'false\nfalse\ntrue\n', 'fn f(x:float|null):bool{return x!=null && x>0.0 && 1/x>0.0} fn main(){println(f(null)) println(f(0.0)) println(f(1.5))}'),
    ('nullable_reversed', 'false\ntrue\n', 'fn f(x:float|null):bool{return null!=x && x>0.0} fn main(){println(f(null)) println(f(1.5))}'),
    ('branch_and', '2.5\n', 'fn f(x:float|null){if(x!=null && true){println(x+1.0)}} fn main(){f(null) f(1.5)}'),
    ('branch_not', '2.5\n', 'fn f(x:float|null){if(!(x==null)){println(x+1.0)}} fn main(){f(null) f(1.5)}'),
    ('branch_else', '0\n2.5\n', 'fn f(x:float|null){if(x==null || false){println(0)}else{println(x+1.0)}} fn main(){f(null) f(1.5)}'),
    ('branch_direct', 'true\n', 'fn f(x:float|null){if(x!=null){println(x>0.0 && !(x<1.0))}} fn main(){f(null) f(1.5)}'),
    ('branch_early', 'false\ntrue\n', 'fn f(x:float|null):bool{if(x==null){return false} return x>0.0 && !(x<1.0)} fn main(){println(f(null)) println(f(1.5))}'),
    ('nullable_union', 'false\ntrue\ntrue\n', 'fn f(x:int|float|null):bool{return x!=null && x>0.0} fn main(){println(f(null)) println(f(1.5)) println(f(2))}'),
    ('nullable_bool', 'false\nfalse\ntrue\n', 'fn f(x:bool|null):bool{return x!=null && !x} fn main(){println(f(null)) println(f(true)) println(f(false))}'),
    ('nullable_effect', 'false\ntrue\n3\ntrue\n', 'fn mark(i:int,b:bool):bool{println(i) return b} fn main(){x:float|null=null println(x!=null&&mark(1,x>0.0)) println(x==null||mark(2,x>0.0)) x=1.0 println(x!=null&&mark(3,x>0.0))}'),
    ('branch_early_or', '0\n1.5\n', 'fn f(x:float|null):float{if(x==null || x<0.0){return 0.0} return x+1.0} fn main(){println(f(null)) println(f(0.5))}'),
    ('nested_nullable', 'false\ntrue\ntrue\n', 'fn f(x:float|null):bool{return x!=null && (x==0.0 || 1/x>0.0)} fn main(){println(f(null)) println(f(0.0)) println(f(0.5))}'),
    ('two_guards', 'false\ntrue\nfalse\n', 'fn f(x:float|null,y:float|null):bool{return !(x==null || y==null) && x>y} fn main(){println(f(null,0.1)) println(f(0.3,0.2)) println(f(1.0,null))}'),
    ('nullable_control', '3\n4\n5\n', 'fn mark(i:int,b:bool):bool{println(i) return b} fn main(){x:float|null=null if(x!=null && mark(1,x>0.0)){println(2)}else{println(3)} x=1.5 if(x==null || mark(4,x>1.0)){println(5)}}'),
    ('view_floatread', '1.25\n2.25\n-0\n1.25\n', 'fn Read(&x:float):float{return x} fn main(){v=1.25 println(Read(v)) println(Read(2.0+0.25)) println(Read(-0.0)) println(v)}'),
    ('view_unionread', '9007199254740993\n3\n2.5\n9007199254740993\n', 'fn Read(&x:int|float):int|float{return x} fn main(){v:int|float=9007199254740993 println(Read(v)) println(Read(7/2)) println(Read(2.5)) println(v)}'),
    ('view_ownview', '18014398509481986\n9007199254740993\n', 'fn Both(&x:int|float,y:int|float):int|float{return x+y} fn main(){v:int|float=9007199254740993 println(Both(v,v)) println(v)}'),
    ('view_onward', '9007199254740993\n5.5\n', 'fn Keep(x:int|float):int|float{return x} fn Both(&x:int|float):int|float{return Keep(x)} fn main(){println(Both(9007199254740993)) println(Both(5.5))}'),
    ('view_reborrow', '4.5\n', 'fn Keep(&x:int|float):int|float{return x} fn Read(&x:int|float):int|float{return Keep(x)} fn main(){println(Read(4.5))}'),
    ('proc_early', 'null\n1.5\nnull\n', 'fn report(x:float){if(x<0.0){return} println(x)} fn main(){println(report(-1.5)) println(report(1.5))}'),
    ('proc_main', '1.5\n3\n', 'println(1.5) return println(3.0)'),
    ('proc_bare', '1.5\n', 'println(1.5) return; println(3.0)'),
    ('proc_nested', '1.5\nnull\n', 'println(println(1.5))'),

    ("nullable_assign", "2\nnull\n", "x:int|null=2 println(x) x=null println(x)"),
    ("nullable_reverse", "true\n", "a:int|null=null println(null==a)"),
    ("nullable_branch", "1\n", "x:float|null=2.0 if(x==null){println(2)}else{println(x/2)}"),
    ("nullable_shadow", "true\n2.5\n", "a:float|null=1.5 if(null!=a){if(true){a:bool|null=null println(a==null)} println(a+1)}"),
    ("nullable_early", "1\n3.5\n", "fn f(x:float|null):float{if(x==null){return 1.0} return x} fn main(){println(f(null)) println(f(3.5))}"),
    ("nullable_write", "null\n", "x:float|null=2.0 if(x!=null){x=null println(x)}"),
    ("nullable_repeat", "false\n", "x:float|null=1.0 if(x!=null){println(x==null)}"),
    ("nullable_both", "null\n-0\ntrue\n", "fn id(x:float|bool|null):bool|null|float{return x} fn main(){println(id(null)) println(id(-0.0)) println(id(true))}"),
    ("nullable_return", "true\n4.5\n", "fn f(x:float|null):float|null{return x} fn main(){println(f(null)==null) println(f(4.5))}"),
    ("nullable_nested", "4\n", "fn f(x:int|null,y:int|null):int{if(x==null){return 1} if(y==null){return x} return x+y} fn main(){println(f(1,3))}"),
    ("scope_inner", "2\n1\n", "x=1.0 if(true){x:float=x+1.0 println(x)} println(x)"),
    ("scope_outer", "3\n2\n", "x=1.0 if(true){x=2.0 x:float=3.0 println(x)} println(x)"),
    ("scope_arms", "3\n", "v=1.0 if(v==2.0){a=2.0 println(a)}else{a=3 println(a)}"),
    ("scope_empty", "6\n", "if(false){}else{b=6.0 println(b)}"),
    ("scope_nested", "0.7\n9\n", "if(1.5>0.5){x:float=0.2 if(x>0.0){x=0.7} println(x)} x=9 println(x)"),
    ("scope_returns", "0.1\n0.3\n", "fn f(n:int):float{if(n>1){a=0.1 return a}else{t=0.3 return t}} fn main(){println(f(2)) println(f(1))}"),
    ("scope_dead", "1\n", "fn f(x:bool):float{if(x){return 1.0}else{return 2.0} return 3.0} fn main(){println(f(true))}"),
    ("false_arm", "2\n", "x:int|float=2 if(x==3){println(1.0/0.0)} else {println(x)}"),
    ("branch", "0\n", "x:int|float=3 y:float=2.0 if(x==3){y=x/2} println(y/2)"),
    ("recursive", "2.5\n", "fn half(v:float,n:int):float{if(n==0){return v} return half(v/2,n-1)} fn main(){println(half(10.0,2))}"),
]
EDGE = [
    ("tagged_negate", "-3\n", "x:int|float=5 y:float=x+2 println(-y/2)", ""),
    ("scalar_format", "0.1\n0.3333333333333333\n0.000001\n", "println(0.1) println(1.0/3.0) println(0.000001)", ""),
    ("scalar_zero", "", "println(1.0/-0.0)", "division by zero"),
]


TEXT = [
    ("bytes", "A\0B\nfalse\n", 'x:int|str="A\0B" println(x) println(x=="A")'),
    ("escaped", '汉字"\\\n', r'x:int|str="汉字\"\\" println(x)'),
    ("frozen", "0\n-0\ntrue\nfalse\nnull\ntrue\n",
     'fn show(&v:float|str|bool|null):str{return str(v)} fn main(){'
     'println(show(0.0)) println(show(-0.0)) println(show(true)) println(show(false)) '
     'println(show(null)) println(show(-0.0)=="-0")}'),
    ("after_exit", "Ku\n", 'x:int|str="Ku" if(false){y=x return null} println(x)'),
    ("take_else", "Ko\n", 'x:int|str="Ko" if(false){y=x println(y)}else{println(x)}'),
    ("two_rewrites", "Ku\na\n", 'x:int|str="Ku" y=x if(true){x="a"}else{x="b"} println(y) println(x)'),
    ("reset", "7\nKu\n", 'x:int|str=7 y=x x="Ku" println(y) println(x)'),
    ("null_copy", "null\nnull\n", 'x:str|null=null if(x==null){y=x println(y)} println(x)'),
    ("borrow_null", "null\n", 'fn read(&x:str|null):str|null{if(x==null)return x return "x"} fn main(){println(read(null))}'),
    ("short_read", "true\nKu\n", 'x:str|int="Ku" println(false || x=="Ku") println(x)'),
    ("assigned_view", "2\n1\n", 'x:int|str=1 y=x.clone() x=2 println(x) println(y)'),
    ("appendreplace", 'c\n', 'fn main(){a="a" b="b" a+=b b="c" println(b)}'),
    ("borrownested", '', 'fn take(x:str,y:str){} fn see(&s:str):str{return s.clone()} fn main(){s="a" take(see(s),s)}'),
    ("tagalias", 'true\n', 'fn see(&s:str):bool{return true} fn take(s:str):bool{return true} fn main(){s:str="a" println(see(s)&&take(s))}'),
    ("aliasStr", '5\n', 'fn str(x:float):float{return x} fn main(){println(str(5.0))}'),
    ("shadowprint", '42', 'fn println(s:str):int{return 42} fn main(){print(println("ok"))}'),
]
TEXT_REJECTIONS = {
    "tagged_move": ('x:int|str=7 y=x println(y) println(x)', b'use of moved value', b'use of moved value'),
    "append_move": ('x="Ku" y="!" x+=y println(x) println(y)', b'use of moved value', b'use of moved value'),
    "appendblock": ('fn main(){a="a" b="b" if(true){a+=b println(b)}}', b'use of moved value', b'use of moved value'),
    "appendalias": ('fn main(){a="a" b="b" c=b a+=c println(c)}', b'use of moved value', b'use of moved value'),
    "appendcall": ('fn make():str{return "b"} fn main(){a="a" b=make() a+=b println(b)}', b'use of moved value', b'use of moved value'),
    "appendif": ('fn main(){a="a" b="b" if(true){println(1)} a+=b println(b)}', b'use of moved value', b'use of moved value'),
    "appendannotated": ('fn main(){a:str="a" b:str="b" a+=b println(b)}', b'use of moved value', b'use of moved value'),
    "mixedmove": ('fn see(&s:str,x:str){} fn main(){v="a" see(v,v)}', b'borrow conflicts', b'conflicting text uses'),
    "inflight": ('fn take(x:str):int{return 1} fn pair(&s:str,i:int){} fn main(){s="a" pair(s,take(s))}', b'borrow conflicts', b'conflicting text uses'),
    "borrow_return": ('fn f(&x:int|str):int|str{return x} fn main(){println(f(7))}', b'cannot move out of borrowed', b'cannot move a borrowed'),
    "conflict": ('fn f(&a:int|str,b:int|str){} fn main(){x:int|str="Ku" f(x,x)}', b'borrow conflicts', b'conflicting text uses'),
    "conditional_move": ('x:int|str="Ku" if(false){y=x} println(x)', b'use of moved value', b'use of moved value'),
    "dead_refine": ('x:str|null="Ku" if(x==null){return null}else{return null} y:str=x println(y)', b'expected str', b'initializer type mismatch'),
    "reversed": ('x:int|str="Ku" println("Ku"==x)', b'cannot apply operator', b'numeric equality type mismatch'),
    "sum": ('x:int|str="Ku" println(x+"a")', b'expected numbers', b'expected numeric operands'),
}


def cases(fixtures):
    for name, expected, source in originals(fixtures):
        yield "original", name, expected, source, ""
    for group, rows in [("simple", SIMPLE), ("control", CONTROL)]:
        for name, expected, source in rows:
            yield group, name, expected, source, ""
    for name, expected, source in TEXT:
        yield "control", "text_"+name, expected, source, ""
    for name, (source, _, _) in TEXT_REJECTIONS.items():
        yield "reject", "text_"+name, None, source, ""
    for name, source in REJECT.items():
        yield "reject", name, None, source, ""
    for name, fault, source in FAULT:
        yield "fault", name, "", source, fault
    for name, expected, source, fault in EDGE:
        yield "edge", name, expected, source, fault


def execute(args, cwd):
    return subprocess.run(args, cwd=cwd, capture_output=True, stdin=subprocess.DEVNULL, timeout=90)


def expected_rejection(name, rust, command):
    if name.startswith("text_"):
        return TEXT_REJECTIONS[name[5:]][1 if rust else 2]
    if name in {"view_compound", "view_mutable"}:
        if rust:
            return b"error[e0910]" if command == "check" else b"cannot modify through borrowed parameter"
        return b"|immutable_parameter|"
    if name in {"not_float", "not_union", "not_nullable"}:
        if rust:
            return b"error[e0001]" if command == "check" else b"invalid unary operation"
        return b"logical not requires bool"
    if name.startswith("scope_"):
        if rust:
            if command == "check":
                return b"error[e0001]"
            return b"already defined" if name == "scope_redeclare" else b"undefined variable"
        return b"duplicate local binding" if name == "scope_redeclare" else b"unknown numeric value"
    if rust and command == "build":
        if name.startswith("constant_"):
            return b"cannot assign to immutable variable"
        if name.startswith("reserved_"):
            return b"is reserved:"
        if name == "negative_union":
            return b"invalid unary operation"
        return b"type error:"
    if rust:
        if name.startswith(("constant_", "reserved_")) or name == "negative_union":
            return b"error[e0001]"
        return b"error[e0301]"
    if name.startswith("return_"):
        return b"return type mismatch"
    if name.startswith("reserved_"):
        return b"reserved name" if name == "reserved_local" else b"|reserved_name|"
    if name.startswith("arg_"):
        return b"|call_argument_type" if name == "arg_int_float" else b"argument type mismatch"
    if name.endswith("_equal"):
        return b"numeric equality type mismatch"
    return {
        "view_floatint": b"argument type mismatch",
        "or_float": b"logical right operand must be bool",
        "and_union": b"logical right operand must be bool",
        **dict.fromkeys(("nullable_wrong_and", "nullable_wrong_or", "no_leak", "assign_result",
                         "branch_or", "branch_early_and", "nonnull_alias"), b"expected numeric operands"),
        "nullable_write_update": b"expected numeric operands",
        "nullable_math": b"expected numeric operands",
        "nullable_invalidated": b"expected numeric operands",
        "nullable_join": b"expected numeric operands",
        "nullable_member": b"incompatible assignment",
        "constant_write": b"invalid reassignment",
        "constant_update": b"invalid update",
        "declared_union": b"expected numeric operands",
        "boolean_order": b"expected numeric operands",
        "boolean_sum": b"expected numeric operands",
        "remainder_union": b"remainder requires integers",
        "negative_union": b"invalid negation",
        "update_int": b"incompatible numeric update",
    }.get(name, b"initializer type mismatch")


def check_one(tool, rust, cwd, name, expected, fault):
    source = cwd / "main.ku"
    exe = cwd / "application"
    command = [tool, "build", *(["--release", "--offline"] if rust else []), "main.ku", "-o", exe]
    if expected is None:
        for args in ([tool, "check", "main.ku"], command):
            result = execute(args, cwd)
            if result.returncode != 1 or not result.stderr or exe.exists():
                return f"invalid input {args[1]} rc={result.returncode} {result.stderr[:180]!r}"
            message = result.stderr.lower()
            if expected_rejection(name, rust, args[1]) not in message:
                return f"missing semantic rejection: {message[:180]!r}"
        return ""
    built = execute(command, cwd)
    if built.returncode or built.stderr or not exe.is_file() or (rust and b"native c ok:" not in built.stdout):
        return f"build rc={built.returncode} {built.stderr[:260]!r}"
    detached = cwd / "detached.txt"
    source.rename(detached)
    try:
        result = execute([exe], cwd)
    finally:
        detached.rename(source)
        exe.unlink()
    actual = (result.returncode, result.stdout, result.stderr)
    wanted = (int(bool(fault)), expected.encode(), (fault + "\n").encode() if fault else b"")
    return "" if actual == wanted else f"expected {wanted!r}, got {actual!r}"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("stage", type=Path)
    parser.add_argument("--ku", required=True, type=Path)
    parser.add_argument("--group", action="append", choices=("original", "simple", "reject", "fault", "control", "edge"))
    parser.add_argument("--case", action="append")
    parser.add_argument("--fixtures", type=Path, help="optional comparison against canonical combinations.tsv")
    parser.add_argument("--reference-only", action="store_true")
    options = parser.parse_args()
    fixtures = options.fixtures or Path(__file__).resolve().parents[2] / "tests/fixtures/dev02/combinations.tsv"
    compilers = [("stage0", options.ku.resolve(strict=True))]
    if not options.reference_only:
        compilers.append(("stage5", (options.stage / "bin/ku-stage5").resolve(strict=True)))
    if options.case:
        unknown = set(options.case) - {case[1] for case in cases(fixtures)}
        if unknown:
            parser.error("unknown cases " + repr(sorted(unknown)))
    count = failed = 0
    for group, name, expected, source, fault in cases(fixtures):
        if options.case and name not in options.case:
            continue
        if group not in (options.group or (["original", "simple", "reject", "fault", "control", "edge"] if not options.case else [group])):
            continue
        if not source.startswith("fn "):
            source = "fn main(){" + source + "}"
        errors = []
        for label, tool in compilers:
            with tempfile.TemporaryDirectory(prefix="ku-num-") as work:
                path = Path(work)
                (path / "main.ku").write_bytes(source.encode())
                try:
                    reason = check_one(tool, label == "stage0", path, name, expected, fault)
                except (OSError, subprocess.TimeoutExpired) as e:
                    reason = str(e)
                if reason:
                    errors.append(f"{label}: {reason}")
        count += 1
        failed += bool(errors)
        print("FAIL" if errors else "PASS", group, name, *errors, flush=True)
    if not count:
        parser.error("empty selection")
    print(f"{count-failed}/{count} cases passed ({', '.join(k for k, _ in compilers)})")
    raise SystemExit(int(failed != 0))


if __name__ == "__main__":
    main()
