import glob,os,numpy as np
from cmp2 import r,ev
c=r('wav/clean.wav');T={}
for f in sorted(glob.glob('wav/*.wav')):
  b=os.path.basename(f)[:-4]
  L=[('in',f)]+[(k,f'out/{b}.{k}_dfn.wav') for k in('def','full','full24')]+[('rnn',f'out/{b}.def_rnn.wav')]
  o=[]
  for k,p in L:
    e=ev(r(p),c);T.setdefault(k,[]).append([e['sisdr'],e['pesq'],e['stoi']]);o.append(f"{k} {e['sisdr']:.1f}/{e['pesq']}/{e['stoi']:.3f}")
  print(f'{b:14}',' | '.join(o))
for k,v in T.items():print(k,np.round(np.mean(v[1:],0),3))
