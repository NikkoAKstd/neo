import ast, json, sys, os
import pathlib
BASE=str(pathlib.Path(__file__).resolve().parents[2]/'upstream'/'hermes-agent'/'tests'/'tools')+'/'
def load(fname):
    src=open(BASE+fname).read()
    tree=ast.parse(src)
    ns={'__builtins__':__builtins__}
    exec("import pytest, time, os, shlex, sys\nfrom pathlib import Path\npipe='|'", ns)
    out={}
    for node in tree.body:
        if isinstance(node,(ast.Assign,)):
            try:
                code=compile(ast.Module([node],[]),fname,'exec')
                exec(code,ns)
            except Exception as e:
                pass
    params={}
    for node in tree.body:
        funcs=[]
        if isinstance(node,ast.FunctionDef): funcs=[node]
        if isinstance(node,ast.ClassDef):
            funcs=[n for n in node.body if isinstance(n,ast.FunctionDef)]
        for f in funcs:
            for d in f.decorator_list:
                if isinstance(d,ast.Call) and getattr(d.func,'attr','')=='parametrize' and len(d.args)>=2:
                    try:
                        v=eval(compile(ast.Expression(d.args[1]),fname,'eval'),ns)
                        params.setdefault(f.name,[]).append(list(v))
                    except Exception as e:
                        pass
    return ns,params
if __name__=='__main__':
    for f in sys.argv[1:]:
        ns,params=load(f)
        print('==',f)
        for k,v in ns.items():
            if k.startswith('_') and isinstance(v,(list,tuple)) and v and not k.startswith('__'):
                print('  var',k,len(v))
        for k,v in params.items():
            print('  param',k,[len(x) for x in v])

def func_literals(fname, funcname):
    """Literals (list/tuple of str) assigned or iterated in a function, in source order."""
    src=open(BASE+fname).read()
    tree=ast.parse(src)
    ns,_=load(fname)
    res=[]
    for node in ast.walk(tree):
        if isinstance(node,ast.FunctionDef) and node.name==funcname:
            for sub in ast.walk(node):
                val=None
                if isinstance(sub,ast.Assign) and isinstance(sub.value,(ast.List,ast.Tuple)): val=sub.value
                if isinstance(sub,ast.For) and isinstance(sub.iter,(ast.List,ast.Tuple)): val=sub.iter
                if val is not None:
                    try:
                        v=eval(compile(ast.Expression(val),fname,'eval'),dict(ns))
                        if v and all(isinstance(x,str) or (isinstance(x,tuple) and x and isinstance(x[0],str)) for x in v): res.append((sub.lineno,list(v)))
                    except Exception: pass
    res.sort(key=lambda x:x[0])
    return [v for _,v in res]
