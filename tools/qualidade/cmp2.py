import numpy as np, scipy.io.wavfile as w, scipy.signal as s
from pesq import pesq
from pystoi import stoi
r=lambda p:(lambda d:d.astype(float)/(32768 if d.dtype==np.int16 else 1))(w.read(p)[1])
def ev(e,c):
    n=min(len(e),len(c));x=s.correlate(e[:n],c[:n],'full',method='fft');d=int(np.argmax(np.abs(x)))-(n-1)
    d=max(d,0);e=e[d:n];c=c[:len(e)];a=e@c/(c@c);sd=10*np.log10((a*c)@(a*c)/((e-a*c)@(e-a*c)))
    R=lambda q:s.resample_poly(q,1,3)
    return dict(delay=d,sisdr=round(sd,2),pesq=round(pesq(16000,R(c),R(e),'wb'),2),stoi=round(stoi(c,e,48000),3),rms=round(float(np.sqrt(np.mean(e**2))),4))
if __name__=='__main__':
    c=r('../dfn/assets/clean_freesound_33711.wav')
    print('clean rms',np.sqrt(np.mean(c**2)),len(c)/48000)
    for f in('../dfn/assets/noisy_snr0.wav','dfn.wav','rnn.wav'):print(f,ev(r(f),c))
