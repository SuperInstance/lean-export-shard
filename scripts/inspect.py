import json,sys,collections
p=sys.argv[1]
keys=collections.Counter(); decls=[]; last_ie=-1; last_in=-1; last_il=-1
id_keys=collections.Counter()
with open(p) as f:
    for ln,line in enumerate(f,1):
        try: o=json.loads(line)
        except Exception as e:
            print("badjson line",ln,repr(line[:80])); break
        if 'meta' in o: keys['meta']+=1; continue
        if 'auxi' in o or (len(o)>0 and 'meta' in o): pass
        k=tuple(sorted(o.keys()))
        keys[k]+=1
        if 'in' in o: last_in=max(last_in,o['in'])
        if 'il' in o: last_il=max(last_il,o['il'])
        if 'ie' in o: last_ie=max(last_ie,o['ie'])
        for dk in ('axiom','def','thm','opaque','quot','inductive'):
            if dk in o:
                decls.append((ln,dk,o[dk].get('name'),o[dk]))
print("lines",ln,"keys:",keys.most_common(25))
print("decls",len(decls),"last_in",last_in,"last_il",last_il,"last_ie",last_ie)
print("first decls:",[(l,k) for l,k,n,_ in decls[:8]])
print("last decl line", decls[-1][0] if decls else None, "kind", decls[-1][1] if decls else None)
