//! Nitido: o DeepFilterNet3 escrito direto, sem o tract no meio.
//!
//! Mesmos pesos (lidos do mesmo .tar.gz) e mesma conta que `tract::DfTract` com
//! `with_thresholds(-100, 100, 100)`: aqui TODOS os estagios rodam em todo quadro e nao existe atalho
//! para ligar. A saida difere da do tract em -137 dB (arredondamento de f32). O que some e o custo do
//! interpretador: no tract, a maior parte do quadro eram formatos, copias e 2100 alocacoes.
//! Aqui nada e alocado depois de `new`.
//!
//! O que sobra e quase so ler os pesos das 5 GRUs (7,9 MB por quadro), ja no limite do cache L3.
//!
//! So serve para o modelo DFN3 embutido: outra arquitetura falha em `new` com erro de formato, nunca
//! calada. Conferir contra o tract: `tools/qualidade/rodar.ps1 -Original`.
use std::collections::HashMap;
use std::io::Read;

use anyhow::{bail, ensure, Context, Result};

use crate::{Complex32, DFState};

pub const HOP: usize = 480;
const FFT: usize = 960;
const FREQS: usize = FFT / 2 + 1;
/// Canais das convolucoes, faixas ERB, raias do filtro profundo e quadros que ele usa.
const C: usize = 64;
const ERB: usize = 32;
const DF: usize = 96;
const ORDER: usize = 5;
/// Tamanho das GRUs e da representacao que liga o codificador aos decodificadores.
const H: usize = 256;
const EMB: usize = 512;
/// exp(-10 ms / 1 s) arredondado como o DeepFilterNet faz.
const ALPHA: f32 = 0.99;
/// Quadros seguidos de silencio digital (todas as amostras exatamente zero) ate parar de rodar a rede.
/// Ate 3 s nada muda. Depois o estado fica congelado: nao sobra som antigo em nenhum buffer, e a fala
/// que vem em seguida sai igual ou melhor do que se a rede tivesse rodado o silencio inteiro (medido
/// com pausas de 10 e 30 s: a normalizacao decai sem fim e a rede estranha a volta). Som baixo NAO e
/// silencio: um unico bit diferente de zero mantem tudo rodando.
const SILENCE: u32 = 300;

// ---------------------------------------------------------------- memoria alinhada

#[derive(Clone, Copy)]
#[repr(C, align(64))]
struct Line([f32; 16]);
/// Bloco de f32 alinhado a 64 bytes, de tamanho fixo.
#[derive(Clone)]
struct Buf(Vec<Line>);
impl Buf {
    fn new(n: usize) -> Self { Buf(vec![Line([0.; 16]); n.div_ceil(16)]) }
    /// Sobra de 16 no fim: os nucleos leem de 16 em 16.
    fn from(v: &[f32]) -> Self {
        let mut b = Self::new(v.len() + 16);
        b[..v.len()].copy_from_slice(v);
        b
    }
}
impl std::ops::Deref for Buf {
    type Target = [f32];
    fn deref(&self) -> &[f32] { unsafe { std::slice::from_raw_parts(self.0.as_ptr() as *const f32, self.0.len() * 16) } }
}
impl std::ops::DerefMut for Buf {
    fn deref_mut(&mut self) -> &mut [f32] { unsafe { std::slice::from_raw_parts_mut(self.0.as_mut_ptr() as *mut f32, self.0.len() * 16) } }
}

// ---------------------------------------------------------------- vetores

/// Um registrador SIMD. Tudo aqui e `inline(always)` para herdar as instrucoes de quem chama
/// (`run_avx2`, `run_avx512`), escolhidas em tempo de execucao: o .exe continua rodando em qualquer CPU.
trait Simd: Copy {
    const N: usize;
    /// Quantos acumuladores cabem sem derramar registrador.
    const ACC: usize;
    const FMA: bool;
    unsafe fn zero() -> Self;
    unsafe fn load(p: *const f32) -> Self;
    unsafe fn store(self, p: *mut f32);
    unsafe fn splat(v: f32) -> Self;
    /// a * b + c
    unsafe fn mla(a: Self, b: Self, c: Self) -> Self;
}
#[derive(Clone, Copy)]
struct Portable([f32; 4]);
impl Simd for Portable {
    const N: usize = 4;
    const ACC: usize = 8;
    const FMA: bool = false;
    #[inline(always)]
    unsafe fn zero() -> Self { Portable([0.; 4]) }
    #[inline(always)]
    unsafe fn load(p: *const f32) -> Self { Portable(*(p as *const [f32; 4])) }
    #[inline(always)]
    unsafe fn store(self, p: *mut f32) { *(p as *mut [f32; 4]) = self.0 }
    #[inline(always)]
    unsafe fn splat(v: f32) -> Self { Portable([v; 4]) }
    #[inline(always)]
    unsafe fn mla(a: Self, b: Self, c: Self) -> Self {
        let (a, b, c) = (a.0, b.0, c.0);
        Portable([a[0] * b[0] + c[0], a[1] * b[1] + c[1], a[2] * b[2] + c[2], a[3] * b[3] + c[3]])
    }
}
#[cfg(target_arch = "x86_64")]
mod x86 {
    use super::Simd;
    use std::arch::x86_64::*;
    impl Simd for __m256 {
        const N: usize = 8;
        const ACC: usize = 12;
        const FMA: bool = true;
        #[inline(always)]
        unsafe fn zero() -> Self { _mm256_setzero_ps() }
        #[inline(always)]
        unsafe fn load(p: *const f32) -> Self { _mm256_loadu_ps(p) }
        #[inline(always)]
        unsafe fn store(self, p: *mut f32) { _mm256_storeu_ps(p, self) }
        #[inline(always)]
        unsafe fn splat(v: f32) -> Self { _mm256_set1_ps(v) }
        #[inline(always)]
        unsafe fn mla(a: Self, b: Self, c: Self) -> Self { _mm256_fmadd_ps(a, b, c) }
    }
    impl Simd for __m512 {
        const N: usize = 16;
        const ACC: usize = 24;
        const FMA: bool = true;
        #[inline(always)]
        unsafe fn zero() -> Self { _mm512_setzero_ps() }
        #[inline(always)]
        unsafe fn load(p: *const f32) -> Self { _mm512_loadu_ps(p) }
        #[inline(always)]
        unsafe fn store(self, p: *mut f32) { _mm512_storeu_ps(p, self) }
        #[inline(always)]
        unsafe fn splat(v: f32) -> Self { _mm512_set1_ps(v) }
        #[inline(always)]
        unsafe fn mla(a: Self, b: Self, c: Self) -> Self { _mm512_fmadd_ps(a, b, c) }
    }
}

// ---------------------------------------------------------------- nucleos

/// R linhas por T registradores de: saida[r][c] = soma em k de x[r][k] * w[r * ws + off[k] + c].
#[inline(always)]
unsafe fn tile<S: Simd, const R: usize, const T: usize>(x: *const f32, xs: usize, w: *const f32, ws: usize, off: &[u32], out: *mut f32, os: usize) {
    let mut a = [[S::zero(); T]; R];
    for (k, &o) in off.iter().enumerate() {
        let p = w.add(o as usize);
        for r in 0..R {
            let v = S::splat(*x.add(r * xs + k));
            for t in 0..T { a[r][t] = S::mla(v, S::load(p.add(r * ws + t * S::N)), a[r][t]); }
        }
    }
    for r in 0..R { for t in 0..T { a[r][t].store(out.add(r * os + t * S::N)); } }
}
#[inline(always)]
unsafe fn cols<S: Simd, const R: usize>(x: *const f32, xs: usize, w: *const f32, ws: usize, off: &[u32], out: *mut f32, os: usize, m: usize) {
    let mut c = 0;
    if R * 8 <= S::ACC { while c + 8 * S::N <= m { tile::<S, R, 8>(x, xs, w.add(c), ws, off, out.add(c), os); c += 8 * S::N; } }
    if R * 4 <= S::ACC { while c + 4 * S::N <= m { tile::<S, R, 4>(x, xs, w.add(c), ws, off, out.add(c), os); c += 4 * S::N; } }
    while c + 2 * S::N <= m { tile::<S, R, 2>(x, xs, w.add(c), ws, off, out.add(c), os); c += 2 * S::N; }
    while c < m { tile::<S, R, 1>(x, xs, w.add(c), ws, off, out.add(c), os); c += S::N; }
}
/// Multiplicacao de matrizes: `n` linhas de `x` (passo `xs`) por `w`, `m` colunas (multiplo de 16).
/// `off[k]` diz onde fica a linha k de `w`; `ws` > 0 da a cada linha a sua propria matriz (grupos).
/// Quem chama garante os tamanhos; `inline(always)` para `ws` = 0 sumir na compilacao.
#[inline(always)]
unsafe fn mm<S: Simd>(n: usize, x: *const f32, xs: usize, w: *const f32, ws: usize, off: &[u32], out: *mut f32, os: usize, m: usize) {
    let mut r = 0;
    while r + 4 <= n { cols::<S, 4>(x.add(r * xs), xs, w.add(r * ws), ws, off, out.add(r * os), os, m); r += 4; }
    while r < n { cols::<S, 1>(x.add(r * xs), xs, w.add(r * ws), ws, off, out.add(r * os), os, m); r += 1; }
}
#[inline(always)]
fn mla<S: Simd>(a: f32, b: f32, c: f32) -> f32 { if S::FMA { a.mul_add(b, c) } else { a * b + c } }
/// As mesmas aproximacoes racionais do tract, para a saida nao mudar.
#[inline(always)]
fn sigmoid<S: Simd>(v: &mut [f32]) {
    for v in v {
        let x = v.max(-18.6).min(18.6);
        let q = x * x;
        let mut p = mla::<S>(-4.433153405e-18, q, 1.169974371e-14);
        for c in [-1.875289645e-11, 4.257889523e-8, 0.00004811817576, 0.008163842030, 0.2499999971] { p = mla::<S>(p, q, c); }
        let mut d = mla::<S>(3.922935744e-6, q, 0.001524872358);
        for c in [0.1159886749, 1.] { d = mla::<S>(d, q, c); }
        *v = x * p / d + 0.5;
    }
}
#[inline(always)]
fn tanh<S: Simd>(v: &mut [f32]) {
    for v in v {
        let x = v.max(-8.9).min(8.9);
        let q = x * x;
        let mut p = mla::<S>(-8.488492677e-14, q, 5.277853000e-11);
        for c in [-2.022500419e-8, 0.00001115424833, 0.003103950131, 0.1308400453, 0.9999999934] { p = mla::<S>(p, q, c); }
        let mut d = mla::<S>(0.0002546136580, q, 0.02449515379);
        for c in [0.4641733162, 1.] { d = mla::<S>(d, q, c); }
        *v = x * p / d;
    }
}
#[inline(always)]
fn relu(v: &mut [f32]) { for v in v { *v = v.max(0.); } }
#[inline(always)]
fn transpose(x: &[f32], rows: usize, cols: usize, y: &mut [f32], ys: usize) {
    assert!(x.len() >= rows * cols && y.len() >= (cols - 1) * ys + rows);
    // Blocos de 8 x 8: cabem no cache e o compilador troca por embaralhamentos.
    for r in (0..rows).step_by(8) {
        for c in (0..cols).step_by(8) {
            for j in c..(c + 8).min(cols) { for i in r..(r + 8).min(rows) { unsafe { *y.get_unchecked_mut(j * ys + i) = *x.get_unchecked(i * cols + j); } } }
        }
    }
}

// ---------------------------------------------------------------- camadas

fn steps(n: usize, by: usize) -> Vec<u32> { (0..n).map(|i| (i * by) as u32).collect() }

/// Convolucao 1x1, 64 -> 64, com vies e ReLU. Dados [raia][canal].
#[derive(Clone)]
struct Point { w: Buf, b: Buf, off: Vec<u32> }
impl Point {
    fn load(g: &Onnx, node: &str) -> Result<Self> {
        let w = g.input(node, 1, &[C, C, 1, 1])?;
        Ok(Self { w: Buf::from(&turn(&w, C, C)), b: Buf::from(&g.input(node, 2, &[C])?), off: steps(C, C) })
    }
    #[inline(always)]
    unsafe fn run<S: Simd>(&self, x: &[f32], y: &mut [f32], f: usize) {
        assert!(x.len() >= f * C && y.len() >= f * C);
        mm::<S>(f, x.as_ptr(), C, self.w.as_ptr(), 0, &self.off, y.as_mut_ptr(), C, C);
        for y in y[..f * C].chunks_exact_mut(C) { for (y, b) in y.iter_mut().zip(&self.b[..C]) { *y = (*y + b).max(0.); } }
    }
}
/// Convolucao 1x1 com dados [canal][raia] (`m` raias), vies e ReLU.
#[derive(Clone)]
struct PointT { w: Buf, b: Vec<f32>, n: usize, m: usize, off: Vec<u32> }
impl PointT {
    fn load(g: &Onnx, node: &str, n: usize, m: usize) -> Result<Self> {
        Ok(Self { w: Buf::from(&g.input(node, 1, &[n, n, 1, 1])?), b: g.input(node, 2, &[n])?, n, m, off: steps(n, m) })
    }
    #[inline(always)]
    unsafe fn run<S: Simd>(&self, x: &[f32], y: &mut [f32]) {
        let (n, m) = (self.n, self.m);
        assert!(x.len() >= n * m && y.len() >= n * m);
        mm::<S>(n, self.w.as_ptr(), n, x.as_ptr(), 0, &self.off, y.as_mut_ptr(), m, m);
        for (y, b) in y.chunks_exact_mut(m).zip(&self.b) { for y in y { *y = (*y + b).max(0.); } }
    }
}
/// Convolucao 1x3 canal a canal, dados [raia][canal]. Tambem a transposta de passo 2.
#[derive(Clone)]
struct Depth([[f32; C]; 3]);
impl Depth {
    fn load(g: &Onnx, node: &str) -> Result<Self> {
        let w = g.input(node, 1, &[C, 1, 1, 3])?;
        Ok(Self(std::array::from_fn(|k| std::array::from_fn(|c| w[c * 3 + k]))))
    }
    #[inline(always)]
    fn run(&self, x: &[f32], y: &mut [f32], f: usize, stride: usize) {
        let [k0, k1, k2] = &self.0;
        let row = |i: usize| -> &[f32; C] { x[i * C..][..C].try_into().unwrap() };
        for (o, y) in y[..f / stride * C].chunks_exact_mut(C).enumerate() {
            let i = o * stride;
            let b = row(i);
            // Fora da borda a parcela nao existe (o tract tambem nao soma zero ali).
            for c in 0..C { y[c] = if i > 0 { row(i - 1)[c] * k0[c] + b[c] * k1[c] } else { b[c] * k1[c] }; }
            if i + 1 < f { let d = row(i + 1); for c in 0..C { y[c] += d[c] * k2[c]; } }
        }
    }
    #[inline(always)]
    fn up(&self, x: &[f32], y: &mut [f32], f: usize) {
        let [k0, k1, k2] = &self.0;
        let row = |i: usize| -> &[f32; C] { x[i * C..][..C].try_into().unwrap() };
        for (i, y) in y[..2 * f * C].chunks_exact_mut(2 * C).enumerate() {
            let a = row(i);
            for c in 0..C { y[c] = a[c] * k1[c]; }
            for c in 0..C { y[C + c] = a[c] * k2[c]; }
            if i + 1 < f { let b = row(i + 1); for c in 0..C { y[C + c] += b[c] * k0[c]; } }
        }
    }
}
/// Atalho do decodificador: ReLU(x * k + b) por canal, somado em `y`.
#[derive(Clone)]
struct Skip { k: [f32; C], b: [f32; C] }
impl Skip {
    fn load(g: &Onnx, node: &str) -> Result<Self> {
        Ok(Self { k: g.input(node, 1, &[C, 1, 1, 1])?.try_into().unwrap(), b: g.input(node, 2, &[C])?.try_into().unwrap() })
    }
    #[inline(always)]
    fn add(&self, x: &[f32], y: &mut [f32]) {
        for (x, y) in x.chunks_exact(C).zip(y.chunks_exact_mut(C)) { for c in 0..C { y[c] += (self.b[c] + x[c] * self.k[c]).max(0.); } }
    }
}
/// Camada linear em grupos: cada grupo leva `i` entradas a `h` saidas.
#[derive(Clone)]
struct Grouped { w: Buf, g: usize, i: usize, h: usize, off: Vec<u32> }
impl Grouped {
    fn load(o: &Onnx, node: &str, g: usize, i: usize, h: usize) -> Result<Self> {
        Ok(Self { w: Buf::from(&o.input(node, 1, &[g, i, h])?), g, i, h, off: steps(i, h) })
    }
    /// Saida com passo `h` arredondado para multiplo de 16.
    #[inline(always)]
    unsafe fn run<S: Simd>(&self, x: &[f32], y: &mut [f32]) {
        let m = self.h.next_multiple_of(16);
        assert!(x.len() >= self.g * self.i && y.len() >= self.g * m);
        mm::<S>(self.g, x.as_ptr(), self.i, self.w.as_ptr(), self.i * self.h, &self.off, y.as_mut_ptr(), m, m);
    }
}
/// Colunas por bloco dos pesos da GRU: cada bloco e lido em sequencia, do comeco ao fim.
const GB: usize = 64;
#[derive(Clone)]
struct Gru { w: Buf, r: Buf, wb: Vec<f32>, rb: Vec<f32>, h: Buf, a: Buf, b: Buf }
impl Gru {
    fn load(g: &Onnx, node: &str) -> Result<Self> {
        let pack = |v: Vec<f32>| -> Buf {
            let mut o = Buf::new(3 * H * H);
            for (k, o) in o.chunks_exact_mut(GB).enumerate() { let (b, i) = (k / H, k % H); for (c, o) in o.iter_mut().enumerate() { *o = v[(b * GB + c) * H + i]; } }
            o
        };
        let b = g.input(node, 3, &[1, 6 * H])?;
        // z e r usam a soma dos dois vieses; h usa cada um no seu lugar.
        let (mut wb, rb) = (b[..3 * H].to_vec(), b[3 * H..].to_vec());
        for i in 0..2 * H { wb[i] += rb[i]; }
        Ok(Self { w: pack(g.input(node, 1, &[1, 3 * H, H])?), r: pack(g.input(node, 2, &[1, 3 * H, H])?), wb, rb: rb[2 * H..].to_vec(), h: Buf::new(H), a: Buf::new(3 * H), b: Buf::new(3 * H) })
    }
    /// y = w * x. Entradas exatamente zero (comuns depois de ReLU) sao puladas: nao mudam a soma e
    /// poupam ler a parte delas nos pesos, que e onde o tempo da GRU vai.
    #[inline(always)]
    unsafe fn mul<S: Simd>(w: &Buf, x: &[f32], y: &mut Buf) {
        let (mut v, mut off, mut n) = ([0f32; H], [0u32; H], 0);
        for (i, x) in x[..H].iter().enumerate() { v[n] = *x; off[n] = (i * GB) as u32; n += (*x != 0.) as usize; }
        assert!(w.len() >= 3 * H * H && y.len() >= 3 * H);
        for b in 0..3 * H / GB { mm::<S>(1, v.as_ptr(), 0, w.as_ptr().add(b * GB * H), 0, &off[..n], y.as_mut_ptr().add(b * GB), 0, GB); }
    }
    #[inline(always)]
    unsafe fn run<S: Simd>(&mut self, x: &[f32]) {
        Self::mul::<S>(&self.w, x, &mut self.a);
        Self::mul::<S>(&self.r, &self.h, &mut self.b);
        let (a, b) = (&mut self.a[..3 * H], &self.b[..3 * H]);
        let (zr, c) = a.split_at_mut(2 * H);
        for ((a, b), k) in zr.iter_mut().zip(b).zip(&self.wb) { *a = *a + b + k; }
        sigmoid::<S>(zr);
        let (z, r) = zr.split_at(H);
        for i in 0..H { c[i] = c[i] + r[i] * (b[2 * H + i] + self.rb[i]) + self.wb[2 * H + i]; }
        tanh::<S>(c);
        for ((h, c), z) in self.h.iter_mut().zip(c).zip(z) { *h = (1. - z) * *c + z * *h; }
    }
}

// ---------------------------------------------------------------- rede

/// Passo das linhas com uma raia de folga de cada lado (convolucao 3 em frequencia).
const PAD: usize = DF + 16;
#[derive(Clone)]
struct Net {
    // Codificador
    erb0: (Buf, Buf, Vec<u32>), erb1: (Depth, Point), erb2: (Depth, Point), erb3: (Depth, Point),
    df0: (Buf, Vec<u32>, PointT), df1: (Vec<f32>, PointT), fc_emb: Grouped, enc_in: Grouped, enc_gru: Gru, enc_out: Grouped,
    // Decodificador das faixas ERB
    erb_in: Grouped, erb_gru: [Gru; 2], erb_out: Grouped, skip: [Skip; 4], up3: (Depth, Point), up2: (Depth, Point), up1: (Depth, Point),
    mask_conv: (Buf, f32, Vec<u32>),
    // Decodificador do filtro profundo
    df_in: Grouped, df_gru: [Gru; 2], df_skip: Grouped, df_out: Grouped,
    path: (Buf, [Vec<u32>; ORDER], PointT),
    // Estado (alem do `h` das GRUs): entradas dos 2 quadros anteriores e c0 dos 4 anteriores.
    erb_hist: [[f32; ERB + 2]; 3],
    spec_hist: Buf,
    c0: Buf,
    at: usize,
    // Rascunho
    e: [Buf; 4], t: [Buf; 3], emb: Buf,
    /// Saidas: ganho por faixa ERB e coeficientes [2 * quadro + (re, im)][raia].
    mask: Buf,
    coefs: Buf,
}
impl Net {
    fn load(enc: &Onnx, erb: &Onnx, df: &Onnx) -> Result<Self> {
        let pair = |g: &Onnx, a: &str, b: &str| -> Result<_> { Ok((Depth::load(g, a)?, Point::load(g, b)?)) };
        let w0 = enc.input("/erb_conv0/1/Conv", 1, &[C, 1, 3, 3])?;
        let path_off = |at: usize| (0..32 * ORDER).map(|k| (((at + 1 + k % ORDER) % ORDER * C * DF) + k / ORDER * DF) as u32).collect();
        let conv3 = |rows: usize, by: usize| (0..rows * 3).map(|k| (k / 3 * by + k % 3) as u32).collect::<Vec<_>>();
        Ok(Net {
            erb0: (Buf::from(&turn(&w0, C, 9)), Buf::from(&enc.input("/erb_conv0/1/Conv", 2, &[C])?), steps(9, C)),
            erb1: pair(enc, "/erb_conv1/0/Conv", "/erb_conv1/1/Conv")?,
            erb2: pair(enc, "/erb_conv2/Conv", "/erb_conv2/Conv_1")?,
            erb3: pair(enc, "/erb_conv3/0/Conv", "/erb_conv3/1/Conv")?,
            df0: (Buf::from(&enc.input("/df_conv0/1/Conv", 1, &[C, 1, 3, 3])?), conv3(3, 2 * PAD), PointT::load(enc, "/df_conv0/2/Conv", C, DF)?),
            df1: (enc.input("/df_conv1/Conv", 1, &[C, 1, 1, 3])?, PointT::load(enc, "/df_conv1/Conv_1", C, DF / 2)?),
            fc_emb: Grouped::load(enc, "/df_fc_emb/0/Einsum", 32, 96, 16)?,
            enc_in: Grouped::load(enc, "/emb_gru/linear_in/0/Einsum", 16, 32, 16)?,
            enc_gru: Gru::load(enc, "/emb_gru/GRU")?,
            enc_out: Grouped::load(enc, "/emb_gru/linear_out/0/Einsum", 16, 16, 32)?,
            erb_in: Grouped::load(erb, "/emb_gru/linear_in/Einsum", 16, 32, 16)?,
            erb_gru: [Gru::load(erb, "/emb_gru/GRU")?, Gru::load(erb, "/emb_gru/GRU_1")?],
            erb_out: Grouped::load(erb, "/emb_gru/linear_out/Einsum", 16, 16, 32)?,
            skip: [Skip::load(erb, "/conv0p/Conv")?, Skip::load(erb, "/conv1p/Conv")?, Skip::load(erb, "/conv2p/Conv")?, Skip::load(erb, "/conv3p/0/Conv")?],
            up3: pair(erb, "/convt3/Conv", "/convt3/Conv_1")?,
            up2: pair(erb, "/convt2/0/ConvTranspose", "/convt2/1/Conv")?,
            up1: pair(erb, "/convt1/ConvTranspose", "/convt1/Conv")?,
            mask_conv: (Buf::from(&erb.input("/conv0_out/0/Conv", 1, &[1, C, 1, 3])?), erb.input("/conv0_out/0/Conv", 2, &[1])?[0], conv3(C, 48)),
            df_in: Grouped::load(df, "/df_gru/linear_in/linear_in.0/Einsum", 8, 64, 32)?,
            df_gru: [Gru::load(df, "/df_gru/gru/GRU")?, Gru::load(df, "/df_gru/gru/GRU_1")?],
            df_skip: Grouped::load(df, "/df_skip/Einsum", 16, 32, 16)?,
            df_out: Grouped::load(df, "/df_out/df_out.0/Einsum", 16, 16, 60)?,
            path: (Buf::from(&df.input("/df_convp/df_convp.1/Conv", 1, &[2 * ORDER, 32, ORDER, 1])?), std::array::from_fn(path_off), PointT::load(df, "/df_convp/df_convp.2/Conv", 2 * ORDER, DF)?),
            erb_hist: [[0.; ERB + 2]; 3], spec_hist: Buf::new(3 * 2 * PAD), c0: Buf::new(ORDER * C * DF), at: 0,
            e: [32, 16, 8, 8].map(|f| Buf::new(f * C)), t: std::array::from_fn(|_| Buf::new(C * DF)), emb: Buf::new(EMB),
            mask: Buf::new(ERB), coefs: Buf::new(2 * ORDER * DF),
        })
    }
    fn reset(&mut self) {
        for g in [&mut self.enc_gru].into_iter().chain(&mut self.erb_gru).chain(&mut self.df_gru) { g.h.fill(0.); }
        self.erb_hist = [[0.; ERB + 2]; 3];
        self.spec_hist.fill(0.);
        self.c0.fill(0.);
        self.at = 0;
    }
    /// Um quadro: `erb` e `spec` (partes reais, depois imaginarias) ja normalizados.
    #[inline(always)]
    unsafe fn run<S: Simd>(&mut self, erb: &[f32; ERB], spec: &[f32; 2 * DF]) {
        let Net { e: [e0, e1, e2, e3], t: [t, u, v], emb, .. } = self;
        // Codificador, ramo ERB: [raia][canal]
        self.erb_hist.rotate_left(1);
        self.erb_hist[2][1..=ERB].copy_from_slice(erb);
        for f in 0..ERB { for k in 0..9 { t[f * 9 + k] = self.erb_hist[k / 3][f + k % 3]; } }
        mm::<S>(ERB, t.as_ptr(), 9, self.erb0.0.as_ptr(), 0, &self.erb0.2, e0.as_mut_ptr(), C, C);
        for y in e0.chunks_exact_mut(C) { for (y, b) in y.iter_mut().zip(&self.erb0.1[..C]) { *y = (*y + b).max(0.); } }
        self.erb1.0.run(e0, t, 32, 2);
        self.erb1.1.run::<S>(t, e1, 16);
        self.erb2.0.run(e1, t, 16, 2);
        self.erb2.1.run::<S>(t, e2, 8);
        self.erb3.0.run(e2, t, 8, 1);
        self.erb3.1.run::<S>(t, e3, 8);
        // Codificador, ramo complexo: [canal][raia]
        self.spec_hist.copy_within(2 * PAD.., 0);
        for g in 0..2 { self.spec_hist[(4 + g) * PAD + 1..][..DF].copy_from_slice(&spec[g * DF..][..DF]); }
        for g in 0..2 { mm::<S>(C / 2, self.df0.0.as_ptr().add(g * C / 2 * 9), 9, self.spec_hist.as_ptr().add(g * PAD), 0, &self.df0.1, t.as_mut_ptr().add(g * C / 2 * DF), DF, DF); }
        self.at = (self.at + 1) % ORDER;
        let c0 = &mut self.c0[self.at * C * DF..][..C * DF];
        self.df0.2.run::<S>(t, c0);
        for ((x, y), k) in c0.chunks_exact(DF).zip(t.chunks_exact_mut(DF / 2)).zip(self.df1.0.chunks_exact(3)) {
            let x: &[f32; DF] = x.try_into().unwrap();
            y[0] = x[0] * k[1] + x[1] * k[2];
            for i in 1..DF / 2 { y[i] = x[2 * i - 1] * k[0] + x[2 * i] * k[1] + x[2 * i + 1] * k[2]; }
        }
        self.df1.1.run::<S>(t, u);
        transpose(u, C, DF / 2, t, C);
        self.fc_emb.run::<S>(t, u);
        for (u, e) in u[..EMB].iter_mut().zip(&e3[..EMB]) { *u = e + u.max(0.); }
        self.enc_in.run::<S>(u, t);
        relu(&mut t[..H]);
        self.enc_gru.run::<S>(t);
        self.enc_out.run::<S>(&self.enc_gru.h, emb);
        relu(emb);
        // Decodificador ERB: ganhos
        self.erb_in.run::<S>(emb, t);
        relu(&mut t[..H]);
        let [g0, g1] = &mut self.erb_gru;
        g0.run::<S>(t);
        g1.run::<S>(&g0.h);
        self.erb_out.run::<S>(&g1.h, t);
        relu(&mut t[..EMB]);
        self.skip[3].add(e3, &mut t[..8 * C]);
        self.up3.0.run(t, u, 8, 1);
        self.up3.1.run::<S>(u, t, 8);
        self.skip[2].add(e2, &mut t[..8 * C]);
        self.up2.0.up(t, u, 8);
        self.up2.1.run::<S>(u, t, 16);
        self.skip[1].add(e1, &mut t[..16 * C]);
        self.up1.0.up(t, u, 16);
        self.up1.1.run::<S>(u, t, 32);
        self.skip[0].add(e0, &mut t[..32 * C]);
        v[..C * 48].fill(0.);
        transpose(t, ERB, C, &mut v[1..], 48);
        mm::<S>(1, self.mask_conv.0.as_ptr(), 0, v.as_ptr(), 0, &self.mask_conv.2, self.mask.as_mut_ptr(), 0, ERB);
        for m in self.mask.iter_mut() { *m += self.mask_conv.1; }
        sigmoid::<S>(&mut self.mask);
        // Decodificador do filtro profundo: coeficientes
        self.df_in.run::<S>(emb, t);
        relu(&mut t[..H]);
        let [g0, g1] = &mut self.df_gru;
        g0.run::<S>(t);
        g1.run::<S>(&g0.h);
        self.df_skip.run::<S>(emb, t);
        for (t, h) in t[..H].iter_mut().zip(&g1.h[..H]) { *t += h; }
        self.df_out.run::<S>(t, u);
        for g in 1..16 { u.copy_within(g * 64..g * 64 + 60, g * 60); }
        tanh::<S>(&mut u[..2 * ORDER * DF]);
        for g in 0..2 { mm::<S>(ORDER, self.path.0.as_ptr().add(g * ORDER * 32 * ORDER), 32 * ORDER, self.c0.as_ptr().add(g * 32 * DF), 0, &self.path.1[self.at], t.as_mut_ptr().add(g * ORDER * DF), DF, DF); }
        self.path.2.run::<S>(t, &mut self.coefs);
        transpose(u, DF, 2 * ORDER, v, DF);
        for (c, v) in self.coefs.iter_mut().zip(v.iter()) { *c += v; }
    }
}

// ---------------------------------------------------------------- filtro completo

#[derive(Clone, Copy, Debug, PartialEq)]
enum Isa { Portable, Avx2, Avx512 }
fn detect() -> Isa {
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
        let z = is_x86_feature_detected!("avx512f") && is_x86_feature_detected!("avx512vl") && is_x86_feature_detected!("avx512dq") && is_x86_feature_detected!("avx512bw");
        return if z { Isa::Avx512 } else { Isa::Avx2 };
    }
    Isa::Portable
}
#[derive(Clone)]
pub struct Dfn3 {
    isa: Isa,
    net: Net,
    st: DFState,
    /// Espectros dos ultimos `ORDER` quadros, em anel; `at` e o mais novo.
    spec: [[Complex32; FREQS]; ORDER],
    at: usize,
    out: [Complex32; FREQS],
    zeros: u32,
}
impl Dfn3 {
    /// Le o modelo embutido no executavel.
    pub fn new() -> Result<Self> { Self::from_targz(include_bytes!("../../models/DeepFilterNet3_onnx.tar.gz")) }
    fn from_targz(b: &[u8]) -> Result<Self> {
        let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(b));
        let [mut enc, mut erb, mut df] = [None, None, None];
        for f in tar.entries()? {
            let mut f = f?;
            let path = f.path()?.into_owned();
            let to = if path.ends_with("enc.onnx") { &mut enc } else if path.ends_with("erb_dec.onnx") { &mut erb } else if path.ends_with("df_dec.onnx") { &mut df } else { continue };
            let mut v = Vec::with_capacity(f.size() as usize);
            f.read_to_end(&mut v)?;
            *to = Some(Onnx::parse(v)?);
        }
        let net = Net::load(&enc.context("enc.onnx")?, &erb.context("erb_dec.onnx")?, &df.context("df_dec.onnx")?)?;
        let mut st = DFState::new(48_000, FFT, HOP, ERB, 2);
        st.init_norm_states(DF);
        Ok(Self { isa: detect(), net, st, spec: [[Complex32::default(); FREQS]; ORDER], at: 0, out: [Complex32::default(); FREQS], zeros: 0 })
    }
    /// Volta ao estado de recem-criado sem recarregar o modelo.
    pub fn reset(&mut self) {
        self.net.reset();
        self.st.reset();
        self.st.init_norm_states(DF);
        self.spec = [[Complex32::default(); FREQS]; ORDER];
        (self.at, self.zeros) = (0, 0);
    }
    /// Para testes: 0 = sem AVX, 1 = no maximo AVX2. Nunca liga o que a CPU nao tem.
    pub fn limit_isa(&mut self, level: u8) {
        self.isa = match (level, detect()) { (0, _) => Isa::Portable, (1, Isa::Avx512) => Isa::Avx2, (_, d) => d };
    }
    /// Um quadro de 10 ms; a saida sai 1440 amostras depois da entrada. Nao aloca.
    pub fn process(&mut self, x: &[f32; HOP], y: &mut [f32; HOP]) {
        self.zeros = if x.iter().all(|v| *v == 0.) { (self.zeros + 1).min(SILENCE + 1) } else { 0 };
        if self.zeros > SILENCE { return y.fill(0.); }
        self.at = (self.at + 1) % ORDER;
        self.st.analysis(x, &mut self.spec[self.at]);
        match self.isa {
            #[cfg(target_arch = "x86_64")]
            Isa::Avx512 => unsafe { self.run_avx512() },
            #[cfg(target_arch = "x86_64")]
            Isa::Avx2 => unsafe { self.run_avx2() },
            _ => unsafe { self.run::<Portable>() },
        }
        self.st.synthesis(&mut self.out, y);
    }
    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx512f,avx512vl,avx512dq,avx512bw,avx2,fma")]
    unsafe fn run_avx512(&mut self) { self.run::<std::arch::x86_64::__m512>() }
    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2,fma")]
    unsafe fn run_avx2(&mut self) { self.run::<std::arch::x86_64::__m256>() }
    #[inline(always)]
    unsafe fn run<S: Simd>(&mut self) {
        let (mut erb, mut cplx, mut planar) = ([0f32; ERB], [Complex32::default(); DF], [0f32; 2 * DF]);
        let now = &self.spec[self.at];
        self.st.feat_erb(now, ALPHA, &mut erb);
        self.st.feat_cplx(&now[..DF], ALPHA, &mut cplx);
        for (i, c) in cplx.iter().enumerate() { planar[i] = c.re; planar[DF + i] = c.im; }
        self.net.run::<S>(&erb, &planar);
        // Sai o quadro de 2 atras: ganhos por faixa em cima, filtro profundo nas 96 raias de baixo.
        self.out = self.spec[(self.at + ORDER - 2) % ORDER];
        self.st.apply_mask(&mut self.out, &self.net.mask);
        let (mut re, mut im) = ([0f32; DF], [0f32; DF]);
        for (o, c) in self.net.coefs.chunks_exact(2 * DF).take(ORDER).enumerate() {
            let s: &[Complex32; DF] = self.spec[(self.at + 1 + o) % ORDER][..DF].try_into().unwrap();
            let (cr, ci) = c.split_at(DF);
            for f in 0..DF {
                re[f] += s[f].re * cr[f] - s[f].im * ci[f];
                im[f] += s[f].re * ci[f] + s[f].im * cr[f];
            }
        }
        for f in 0..DF { self.out[f] = Complex32::new(re[f], im[f]); }
    }
}

// ---------------------------------------------------------------- leitura do ONNX

fn turn(w: &[f32], rows: usize, cols: usize) -> Vec<f32> { (0..rows * cols).map(|k| w[k % rows * cols + k / rows]).collect() }
/// O minimo de protobuf para achar os pesos: cada no pelo nome e os tensores que ele recebe.
struct Onnx { raw: Vec<u8>, nodes: HashMap<String, Vec<String>>, tensors: HashMap<String, (Vec<usize>, std::ops::Range<usize>)> }
/// Campos de uma mensagem: numero e, se for um bloco, onde ele esta; senao o valor inteiro.
fn fields(b: &[u8], mut r: std::ops::Range<usize>) -> Result<Vec<(u64, std::ops::Range<usize>, u64)>> {
    let varint = |at: &mut usize| -> Result<u64> {
        let (mut v, mut s) = (0u64, 0);
        loop {
            let c = *b.get(*at).context("onnx cortado")?;
            *at += 1;
            v |= ((c & 127) as u64) << s;
            s += 7;
            if c < 128 { return Ok(v); }
            ensure!(s < 64, "varint");
        }
    };
    let mut out = vec![];
    while r.start < r.end {
        let key = varint(&mut r.start)?;
        let (mut val, mut span) = (0, 0..0);
        match key & 7 {
            0 => val = varint(&mut r.start)?,
            2 => { let n = varint(&mut r.start)? as usize; ensure!(n <= r.end - r.start, "onnx cortado"); span = r.start..r.start + n; r.start += n; }
            1 => r.start += 8,
            5 => r.start += 4,
            t => bail!("tipo {t} no onnx"),
        }
        out.push((key >> 3, span, val));
    }
    Ok(out)
}
impl Onnx {
    fn parse(raw: Vec<u8>) -> Result<Self> {
        let (mut nodes, mut tensors) = (HashMap::new(), HashMap::new());
        let text = |r: std::ops::Range<usize>| String::from_utf8_lossy(&raw[r]).into_owned();
        // TensorProto: dims = 1, data_type = 2 (1 = f32), name = 8, raw_data = 9
        let tensor = |r| -> Result<Option<(String, Vec<usize>, std::ops::Range<usize>)>> {
            let (mut name, mut dims, mut data, mut ty) = (String::new(), vec![], 0..0, 0);
            for (n, s, v) in fields(&raw, r)? { match n { 1 => dims.push(v as usize), 2 => ty = v, 8 => name = text(s), 9 => data = s, _ => () } }
            Ok((ty == 1 && data.len() == 4 * dims.iter().product::<usize>()).then_some((name, dims, data)))
        };
        for (_, graph, _) in fields(&raw, 0..raw.len())?.into_iter().filter(|f| f.0 == 7) {
            for (n, s, _) in fields(&raw, graph)? {
                match n {
                    5 => if let Some((n, d, r)) = tensor(s)? { tensors.insert(n, (d, r)); },
                    // NodeProto: input = 1, output = 2, name = 3, attribute = 5 (valor de Constant: campo 5)
                    1 => {
                        let (mut name, mut inp, mut out) = (String::new(), vec![], String::new());
                        for (n, s, _) in fields(&raw, s)? {
                            match n {
                                1 => inp.push(text(s)),
                                2 if out.is_empty() => out = text(s),
                                3 => name = text(s),
                                5 => for (n, s, _) in fields(&raw, s)? { if n == 5 { if let Some((_, d, r)) = tensor(s)? { tensors.insert(out.clone(), (d, r)); } } },
                                _ => (),
                            }
                        }
                        nodes.insert(name, inp);
                    }
                    _ => (),
                }
            }
        }
        Ok(Self { raw, nodes, tensors })
    }
    fn input(&self, node: &str, i: usize, dims: &[usize]) -> Result<Vec<f32>> {
        let name = self.nodes.get(node).and_then(|n| n.get(i)).with_context(|| format!("falta {node} [{i}]"))?;
        let (d, r) = self.tensors.get(name).with_context(|| format!("falta o peso de {node} [{i}]"))?;
        ensure!(d == dims, "{node} [{i}]: formato {d:?}, esperado {dims:?}");
        Ok(self.raw[r.clone()].chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect())
    }
}
