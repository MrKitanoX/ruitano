//! Fila SPSC sem travas (f32) entre threads de audio. Um produtor, um consumidor; nunca aloca depois de criada.
use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicUsize, Ordering::*};
use std::sync::Arc;
struct Inner { buf: Box<[UnsafeCell<f32>]>, head: AtomicUsize, tail: AtomicUsize }
unsafe impl Send for Inner {}
unsafe impl Sync for Inner {}
pub struct RingTx(Arc<Inner>);
pub struct RingRx(Arc<Inner>);
/// `cap` e arredondada para potencia de 2.
pub fn ring(cap: usize) -> (RingTx, RingRx) {
    let n = cap.max(2).next_power_of_two();
    let i = Arc::new(Inner { buf: (0..n).map(|_| UnsafeCell::new(0.0)).collect(), head: AtomicUsize::new(0), tail: AtomicUsize::new(0) });
    (RingTx(i.clone()), RingRx(i))
}
impl RingTx {
    /// Escreve o que couber; devolve quantas amostras entraram.
    pub fn push(&mut self, s: &[f32]) -> usize {
        let i = &*self.0;
        let (h, t) = (i.head.load(Relaxed), i.tail.load(Acquire));
        let n = s.len().min(i.buf.len() - h.wrapping_sub(t));
        for (k, v) in s[..n].iter().enumerate() { unsafe { *i.buf[h.wrapping_add(k) & (i.buf.len() - 1)].get() = *v } }
        i.head.store(h.wrapping_add(n), Release);
        n
    }
}
impl RingRx {
    /// Le ate `out.len()`; devolve quantas amostras saíram.
    pub fn pop(&mut self, out: &mut [f32]) -> usize {
        let i = &*self.0;
        let (t, h) = (i.tail.load(Relaxed), i.head.load(Acquire));
        let n = out.len().min(h.wrapping_sub(t));
        for (k, v) in out[..n].iter_mut().enumerate() { *v = unsafe { *i.buf[t.wrapping_add(k) & (i.buf.len() - 1)].get() } }
        i.tail.store(t.wrapping_add(n), Release);
        n
    }
    pub fn len(&self) -> usize { self.0.head.load(Acquire).wrapping_sub(self.0.tail.load(Relaxed)) }
    pub fn is_empty(&self) -> bool { self.len() == 0 }
}
#[cfg(test)]
mod tests {
    #[test]
    fn ordem_entre_threads() {
        let (mut t, mut r) = super::ring(1024);
        let h = std::thread::spawn(move || { let mut k = 0u32; while k < 1_000_000 { k += t.push(&[k as f32]) as u32; } });
        let (mut e, mut b) = (0u32, [0f32; 480]);
        while e < 1_000_000 { let n = r.pop(&mut b); for v in &b[..n] { assert_eq!(*v, e as f32); e += 1; } }
        h.join().unwrap();
    }
}
