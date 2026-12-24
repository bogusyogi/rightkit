import numpy as np, soundfile as sf
F = np.load('scripts/mel_filters.npz')['mel_128'].astype(np.float64)
N_FFT, HOP = 400, 160
def log_mel(audio):
    a = np.pad(audio.astype(np.float64), (N_FFT//2, N_FFT//2), mode='reflect')
    win = np.hanning(N_FFT+1)[:-1]
    nfr = 1 + (len(a)-N_FFT)//HOP
    fr = np.stack([a[i*HOP:i*HOP+N_FFT]*win for i in range(nfr)], axis=1)
    spec = np.fft.rfft(fr, n=N_FFT, axis=0)
    mag = (np.abs(spec)**2)[:, :-1]
    mel = F @ mag
    lm = np.log10(np.clip(mel, 1e-10, None))
    lm = np.maximum(lm, lm.max()-8.0)
    return ((lm+4.0)/4.0).astype(np.float32)
def mel30(wav):
    d,sr = sf.read(wav); assert sr==16000
    if d.ndim>1: d=d.mean(1)
    pad = np.zeros(480000, np.float32); n=min(len(d),480000); pad[:n]=d[:n]
    return log_mel(pad)
if __name__=='__main__':
    import sys
    m = mel30(sys.argv[1]); print('mel', m.shape, 'min %.3f max %.3f mean %.3f'%(m.min(),m.max(),m.mean()))
    if len(sys.argv)>2: m.tofile(sys.argv[2]); print('wrote', sys.argv[2])
