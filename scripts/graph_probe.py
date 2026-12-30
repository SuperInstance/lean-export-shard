import json,collections,sys
p=sys.argv[1]
names={}; exprs={}; decls=[]; decl_name_ids={}; name_to_decl={}; raw_lines=[]
with open(p) as f:
  for ln,line in enumerate(f,1):
    if not line.endswith('\n'): break
    o=json.loads(line)
    raw_lines.append(line)
    if 'meta' in o: continue
    if 'in' in o: names[o['in']]=o
    elif 'il' in o: pass
    elif 'ie' in o: exprs[o['ie']]=o
    else:
      kind=[k for k in ('axiom','def','thm','opaque','quot','inductive') if k in o][0]
      inner=o[kind]
      ids=[]
      if kind=='inductive':
        for t in inner['types']: ids.append(t['name'])
        for c in inner['ctors']: ids.append(c['name'])
        for r in inner['recs']: ids.append(r['name'])
      else: ids.append(inner['name'])
      idx=len(decls); decls.append((ln,kind,o,ids))
      for i in ids: name_to_decl[i]=idx
# build expr closure deps
def expr_consts(root, acc):
  seen=set(); st=[root]
  while st:
    e=st.pop()
    if e in seen: continue
    seen.add(e)
    n=exprs[e]
    if 'const' in n: acc.append(n['const']['name'])
    if 'proj' in n: acc.append(n['proj']['typeName'])
    for k in ('app',):
      if k in n: st += [n[k]['fn'], n[k]['arg']]
    for k in ('lam','forallE'):
      if k in n: st += [n[k]['type'], n[k]['body']]
    if 'letE' in n: st += [n['letE']['type'], n['letE']['value'], n['letE']['body']]
    if 'mdata' in n: st.append(n['mdata']['expr'])
  return seen
edges=[]; unresolved=0; fwd=0
for idx,(ln,kind,o,ids) in enumerate(decls):
  inner=o[kind]; roots=[]; allids=[]
  if kind=='axiom': roots=[inner['type']]
  elif kind in ('def','thm','opaque'): roots=[inner['type'],inner['value']]; allids=inner.get('all',[])
  elif kind=='quot': roots=[inner['type']]; allids=inner.get('levelParams',[]) and [] # no all
  elif kind=='inductive':
    for t in inner['types']: roots.append(t['type']); allids+=t.get('all',[])
    for c in inner['ctors']: roots.append(c['type'])
    for r in inner['recs']:
      roots.append(r['type']); allids+=r.get('all',[])
      for rule in r['rules']: roots.append(rule['rhs'])
  cids=[]
  for r in roots: expr_consts(r,cids)
  es=set()
  for nid in cids:
    t=name_to_decl.get(nid)
    if t is None: unresolved+=1
    elif t<idx: es.add(t)
    elif t>idx: fwd+=1
  for nid in allids:
    t=name_to_decl.get(nid)
    if t is None: unresolved+=1
    elif t<idx: es.add(t)
    elif t>idx: fwd+=1
  edges.append(sorted(es))
print("decls",len(decls),"edges",sum(len(e) for e in edges),"unresolved",unresolved,"fwd",fwd)
# weak components
par=list(range(len(decls)))
def find(x):
  while par[x]!=x: par[x]=par[par[x]]; x=par[x]
  return x
def union(a,b):
  a=find(a); b=find(b)
  if a!=b: par[a]=b
for i,es in enumerate(edges):
  for j in es: union(i,j)
comp=collections.Counter(find(i) for i in range(len(decls)))
print("components",len(comp),"top sizes",comp.most_common(10))
# transitive closure sizes sample
memo={}
def clos(i):
  if i in memo: return memo[i]
  s={i}
  for j in edges[i]: s |= clos(j)
  memo[i]=s; return s
cs=[len(clos(i)) for i in range(len(decls))]
print("closure max",max(cs),"mean",sum(cs)/len(cs),"last",cs[-1])
# expr closure of decls sample / lines attribution
sizes=sorted(comp.values(), reverse=True)
print("component sizes (descending):", sizes)
print("giant component dominates?", sizes[0] > len(decls)*0.9)
