//! Qualidade e custo do Denoiser de verdade (o mesmo arquivo do app). Ver rodar.ps1.
//! Casos em ate 3 threads; o tempo e medido depois, com um caso de cada vez.
use std::alloc::{GlobalAlloc, Layout, System};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Instant;
pub const HOP: usize = 480;
#[allow(dead_code)]
#[path = "../../../src/dsp/denoise.rs"]
mod denoise;
use denoise::{Denoiser, LATENCY};

struct Conta;
static N: AtomicUsize = AtomicUsize::new(0);
static VIVO: AtomicUsize = AtomicUsize::new(0);
static PICO: AtomicUsize = AtomicUsize::new(0);
unsafe impl GlobalAlloc for Conta {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        N.fetch_add(1, Relaxed);
        PICO.fetch_max(VIVO.fetch_add(l.size(), Relaxed) + l.size(), Relaxed);
        System.alloc(l)
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) { VIVO.fetch_sub(l.size(), Relaxed); System.dealloc(p, l) }
}
#[global_allocator]
static A: Conta = Conta;

fn le(p: &Path) -> Vec<f32> {
    let mut r = hound::WavReader::open(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    assert_eq!((r.spec().sample_rate, r.spec().channels), (48000, 1));
    if r.spec().sample_format == hound::SampleFormat::Float { r.samples::<f32>().map(|s| s.unwrap()).collect() }
    else { r.samples::<i16>().map(|s| s.unwrap() as f32 / 32768.).collect() }
}
fn grava(p: &Path, x: &[f32]) {
    let s = hound::WavSpec { channels: 1, sample_rate: 48000, bits_per_sample: 32, sample_format: hound::SampleFormat::Float };
    let mut w = hound::WavWriter::create(p, s).unwrap();
    for v in x { w.write_sample(*v).unwrap() }
    w.finalize().unwrap();
}
struct Rng(u64);
impl Rng { fn next(&mut self) -> f32 { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; (self.0 >> 40) as f32 / (1u64 << 23) as f32 - 1. } }
fn pw(x: &[f32]) -> f64 { x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len().max(1) as f64 }
fn db(x: f64) -> f64 { 10. * x.max(1e-20).log10() }
fn chiado(n: usize) -> Vec<f32> { let mut r = Rng(11); (0..n).map(|_| r.next()).collect() }
fn ventilador(n: usize) -> Vec<f32> {
    let (mut r, mut a, mut b) = (Rng(22), 0f32, 0f32);
    (0..n).map(|i| {
        let t = i as f32 / 48000.;
        a += (r.next() - a) * 0.03; b += (a - b) * 0.2;
        let h: f32 = (1..6).map(|k| (t * 47. * k as f32 * std::f32::consts::TAU).sin() / k as f32).sum();
        b * (1. + 0.3 * (t * 8. * std::f32::consts::TAU).sin()) + h * 0.03
    }).collect()
}
fn teclado(n: usize) -> Vec<f32> {
    let (mut r, mut v) = (Rng(33), vec![0f32; n]);
    let mut at = 3000;
    while at + 4000 < n {
        let (f, g) = (1800. + 1400. * r.next(), 0.6 + 0.4 * r.next());
        for i in 0..4000 {
            let e = (-(i as f32) / 350.).exp();
            v[at + i] += g * e * (0.6 * r.next() + 0.5 * (i as f32 * f / 48000. * std::f32::consts::TAU).sin());
        }
        at += 4800 + ((r.next() + 1.) * 4000.) as usize;
    }
    v
}
fn vozes(n: usize, d: &Path) -> Vec<f32> {
    let (a, b) = (le(&d.join("fundo1.wav")), le(&d.join("fundo2.wav")));
    (0..n).map(|i| a[i % a.len()] + b[(i + 30000) % b.len()] + 0.6 * a[(i + 200000) % a.len()] + 0.6 * b[(i + 90000) % b.len()]).collect()
}
struct Caso { nome: String, x: Vec<f32>, limpo: Vec<f32>, y: Vec<f32>, o: Vec<f32> }
fn roda(x: &[f32], mut cada: impl FnMut(f64)) -> Vec<f32> {
    let mut d = Denoiser::new();
    let mut y = Vec::with_capacity(x.len());
    for c in x.chunks_exact(HOP) {
        let mut f: [f32; HOP] = c.try_into().unwrap();
        let t = Instant::now();
        d.process(&mut f, 1.);
        cada(t.elapsed().as_secs_f64() * 1e3);
        y.extend_from_slice(&f);
    }
    y
}
/// O DeepFilterNet original (tract), com todos os estagios ligados.
#[cfg(feature = "original")]
fn original(x: &[f32]) -> Vec<f32> {
    use df::tract::*;
    let p = RuntimeParams::default().with_thresholds(-100., 100., 100.);
    let mut m = DfTract::new(DfParams::default(), &p).unwrap();
    let mut y = vec![0f32; x.len()];
    for (x, y) in x.chunks_exact(HOP).zip(y.chunks_exact_mut(HOP)) {
        m.process(ndarray::ArrayView2::from_shape((1, HOP), x).unwrap(), ndarray::ArrayViewMut2::from_shape((1, HOP), y).unwrap()).unwrap();
    }
    y
}
#[cfg(not(feature = "original"))]
fn original(_: &[f32]) -> Vec<f32> { panic!("use rodar.ps1 -Original") }
fn sisdr(y: &[f32], c: &[f32]) -> f64 {
    let (y, c) = (&y[LATENCY..], &c[..y.len() - LATENCY]);
    let a = y.iter().zip(c).map(|(p, q)| *p as f64 * *q as f64).sum::<f64>() / c.iter().map(|q| (*q as f64).powi(2)).sum::<f64>();
    let e: Vec<f32> = y.iter().zip(c).map(|(p, q)| p - a as f32 * q).collect();
    db(a * a * pw(c)) - db(pw(&e))
}
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dir = Path::new(a.get(1).map(|s| s.as_str()).unwrap_or("dados"));
    let gravar = a.get(2).is_some_and(|s| s == "gravar");
    let orig = a.get(2).is_some_and(|s| s == "original");
    let voltas: usize = a.get(3).and_then(|s| s.parse().ok()).unwrap_or(7);
    let mut v = le(&dir.join("fala.wav"));
    v.truncate(v.len() / HOP * HOP);
    // Pico em -9 dBFS, sem deixar o ruido somado estourar.
    let g = 0.35 / v.iter().fold(0f32, |m, s| m.max(s.abs()));
    v.iter_mut().for_each(|s| *s *= g);
    let n = v.len();
    let mut casos = vec![];
    for (nome, r) in [("chiado", chiado(n)), ("ventilador", ventilador(n)), ("teclado", teclado(n)), ("vozes", vozes(n, dir))] {
        for snr in [5., 15.] {
            let g = (pw(&v) / pw(&r) / 10f64.powf(snr / 10.)).sqrt() as f32;
            casos.push(Caso { nome: format!("{nome}_{snr}"), x: v.iter().zip(&r).map(|(s, r)| s + r * g).collect(), limpo: v.clone(), y: vec![], o: vec![] });
        }
    }
    let mut r = Rng(5);
    casos.push(Caso { nome: "sala_quieta".into(), x: v.iter().map(|s| s + r.next() * 1e-3).collect(), limpo: v.clone(), y: vec![], o: vec![] });
    let t = Instant::now();
    let por = casos.len().div_ceil(3);
    std::thread::scope(|s| for lote in casos.chunks_mut(por) {
        s.spawn(move || for c in lote { c.y = roda(&c.x, |_| ()); if orig { c.o = original(&c.x) } });
    });
    println!("{} casos de {:.1} s em {:.1} s\n{:14} {:>9} {:>9}   diferenca para a referencia", casos.len(), n as f64 / 48000., t.elapsed().as_secs_f64(), "caso", "SI-SDR in", "SI-SDR");
    std::fs::create_dir_all(dir.join("ref")).unwrap();
    let mut pior = -200f64;
    for c in &casos {
        let atrasado: Vec<f32> = std::iter::repeat(0.).take(LATENCY).chain(c.x.iter().copied()).take(c.x.len()).collect();
        let p = dir.join("ref").join(format!("{}.wav", c.nome));
        let dif = if gravar { grava(&p, &c.y); "gravada".into() } else if !orig && !p.exists() { "sem referencia (use -Gravar)".into() } else {
            let q = if orig { c.o.clone() } else { le(&p) };
            let e: Vec<f32> = c.y.iter().zip(&q).map(|(a, b)| a - b).collect();
            if e.iter().all(|v| *v == 0.) && q.len() == c.y.len() { "identica".into() } else {
                let d = db(pw(&e)) - db(pw(&q));
                pior = pior.max(if q.len() == c.y.len() { d } else { 0. });
                format!("{d:.1} dB (maior amostra {:.1} dBFS)", 20. * e.iter().fold(1e-10f32, |m, v| m.max(v.abs())).log10())
            }
        };
        println!("{:14} {:9.2} {:9.2}   {dif}", c.nome, sisdr(&atrasado, &c.limpo), sisdr(&c.y, &c.limpo));
    }
    // Custo: minimo de cada quadro entre as voltas, para tirar o que os outros programas atrapalham.
    let x = &casos[0].x;
    let (vivo, _) = (VIVO.load(Relaxed), PICO.store(VIVO.load(Relaxed), Relaxed));
    let t = Instant::now();
    let mut d = Denoiser::new();
    let abre = t.elapsed();
    let (mem, pico) = (VIVO.load(Relaxed) - vivo, PICO.load(Relaxed) - vivo);
    let quadro = |k: usize| -> [f32; HOP] { x[k * HOP..][..HOP].try_into().unwrap() };
    for k in 0..200 { d.process(&mut quadro(k), 1.); }
    let n0 = N.load(Relaxed);
    for k in 200..400 { d.process(&mut quadro(k), 1.); }
    let aloc = (N.load(Relaxed) - n0) as f64 / 200.;
    drop(d);
    let quadros = x.len() / HOP;
    let (mut min, mut todos) = (vec![f64::MAX; quadros], vec![]);
    for _ in 0..voltas {
        let mut k = 0;
        roda(x, |ms| { min[k] = min[k].min(ms); todos.push(ms); k += 1; });
    }
    let est = |v: &mut Vec<f64>| { v.sort_by(|a, b| a.total_cmp(b)); (v.iter().sum::<f64>() / v.len() as f64, v[v.len() / 2], v[v.len() * 99 / 100]) };
    let (a, b) = (est(&mut min), est(&mut todos));
    println!("\nms por quadro de 10 ms ({voltas} voltas)\n  minimo de cada quadro: media {:.4}  p50 {:.4}  p99 {:.4}\n  todas as medidas:      media {:.4}  p50 {:.4}  p99 {:.4}", a.0, a.1, a.2, b.0, b.1, b.2);
    println!("alocacoes por quadro: {aloc:.1}\nmemoria do filtro: {:.1} MB (pico ao abrir {:.1} MB, {:.0} ms)", mem as f64 / 1e6, pico as f64 / 1e6, abre.as_secs_f64() * 1e3);
    if pior > -80. { println!("\nATENCAO: saida diferente da referencia ({pior:.1} dB; alvo <= -80 dB)"); std::process::exit(2) }
}
