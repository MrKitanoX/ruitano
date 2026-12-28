//! "Ajustar para mim": ouve o ambiente, ouve a voz e acerta filtro, volume da voz e volume do microfone.
//! Nada e gravado: so le o medidor que o motor ja publica. Na mesma linha da tela, a voz que estoura tem conserto.
use super::{theme::{self, Pal}, widgets::*, App};
use crate::{platform, shared::{getf, Shared}};
use egui::{pos2, vec2, Id, Rect, Sense, Ui};
use std::{sync::{atomic::Ordering::Relaxed, Arc, Mutex}, time::{Duration, Instant}};

const QUIET: Duration = Duration::from_secs(3);
const SPEECH: Duration = Duration::from_secs(7);
/// O fim de uma frase nao entra na medida do ambiente.
const SKIP: Duration = Duration::from_millis(700);
const EVERY: Duration = Duration::from_millis(25);
/// Quanto cada toque em "Abaixar" tira do microfone.
const LESS: f32 = -4.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Advice { /** falou baixo demais ou nem falou */ Silent, Set { intensity: f32, mic: f32, /** altura da fala (dBFS) */ voice: f32 } }
/// (quanto a voz passa do ruido, em dB; intensidade)
const CURVE: [(f32, f32); 4] = [(10.0, 1.0), (18.0, 0.92), (30.0, 0.8), (42.0, 0.6)];
fn filter(over: f32) -> f32 {
    let i = CURVE.iter().rposition(|c| over >= c.0);
    let v = match i { None => CURVE[0].1, Some(i) if i + 1 == CURVE.len() => CURVE[i].1, Some(i) => { let (a, b) = (CURVE[i], CURVE[i + 1]); a.1 + (b.1 - a.1) * (over - a.0) / (b.0 - a.0) } };
    (v * 100.0).round() / 100.0
}
fn db(v: f32) -> f32 { 20.0 * v.max(1e-6).log10() }
/// O valor abaixo do qual esta a fracao `q` das leituras.
fn at(v: &[f32], q: f32) -> f32 {
    let mut v: Vec<f32> = v.iter().copied().filter(|x| x.is_finite()).collect();
    v.sort_by(f32::total_cmp);
    if v.is_empty() { 0.0 } else { v[((v.len() - 1) as f32 * q) as usize] }
}
/// `quiet` e `speech`: forca do microfone (0 a 1) em cada leitura. `hits`: quantas vezes a fala bateu no topo.
pub fn advise(quiet: &[f32], speech: &[f32], hits: u32) -> Advice {
    let (noise, voice) = (db(at(quiet, 0.6)), db(at(speech, 0.85)));
    let over = voice - noise;
    if voice < -62.0 || over < 6.0 { return Advice::Silent; }
    // quanto menos a voz passa do ruido, mais filtro
    let intensity = filter(over);
    // o volume da voz cuida do resto; aqui so o que ele nao alcanca
    let mic = if hits >= 3 { -6.0 } else if voice < -44.0 && over > 14.0 { (-34.0 - voice).min(10.0) } else { 0.0 };
    Advice::Set { intensity, mic, voice }
}
/// O que mudou, em numeros. `was` e `now`: (filtro, volume; `None` = automatico).
fn story(was: (f32, Option<f32>), now: (f32, f32)) -> String {
    let p = |v: f32| (v * 100.0).round() as i32;
    let (f, v) = (p(was.0) != p(now.0), was.1.map(p) != Some(p(now.1)));
    let filter = if f { format!("filtro de {} para {}", p(was.0), p(now.0)) } else { format!("filtro em {}", p(now.0)) };
    let volume = match was.1 { Some(w) if v => format!("volume de {}% para {}%", p(w), p(now.1)), _ => format!("volume em {}%", p(now.1)) };
    format!("{}: {filter} e {volume}.", if f || v { "Pronto" } else { "Já estava certo" })
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step { Idle, Quiet(f32), Speech(f32), /** fim: o conselho e quanto o microfone andou */ Done(Advice, f32), /** so o microfone: quanto andou */ Moved(f32) }
#[derive(Clone)]
struct Before { intensity: f32, enabled: bool, auto_volume: bool, volume: f32, all: bool, mic: f32, id: Option<String> }
pub struct Tune {
    /// (vez, etapa): uma thread de outra vez nao escreve mais
    run: Arc<Mutex<(u32, Step)>>,
    note: Option<String>,
    undo: Option<Before>,
    /// quando a voz estourou pela ultima vez
    over: Option<Instant>,
}
impl Default for Tune { fn default() -> Self { Self { run: Arc::new(Mutex::new((0, Step::Idle))), note: None, undo: None, over: None } } }
impl Tune {
    pub fn busy(&self) -> bool { !matches!(self.run.lock().unwrap().1, Step::Idle) }
    pub fn cancel(&mut self) { let mut r = self.run.lock().unwrap(); *r = (r.0.wrapping_add(1), Step::Idle); }
    /// `f` roda fora da janela e anda pelas etapas; devolver a ultima encerra. `false` ao publicar = desistiram.
    fn spawn(&mut self, ctx: &egui::Context, first: Step, f: impl FnOnce(&dyn Fn(Step) -> bool) -> Step + Send + 'static) {
        self.cancel();
        let (run, ctx) = (self.run.clone(), ctx.clone());
        let me = { let mut r = run.lock().unwrap(); r.1 = first; r.0 };
        std::thread::spawn(move || {
            let put = |s: Step| { let mut r = run.lock().unwrap(); if r.0 != me { return false; } r.1 = s; true };
            let end = f(&put);
            put(end);
            ctx.request_repaint();
        });
    }
    fn listen(&mut self, ctx: &egui::Context, sh: &'static Shared, id: Option<String>, real: bool) {
        self.note = None;
        self.spawn(ctx, Step::Quiet(0.0), move |put| {
            let hear = |total: Duration, skip: Duration, step: fn(f32) -> Step| {
                let (t, mut v) = (Instant::now(), Vec::new());
                while t.elapsed() < total {
                    std::thread::sleep(EVERY);
                    if t.elapsed() >= skip { v.push(getf(&sh.mic_level)); }
                    if !put(step((t.elapsed().as_secs_f32() / total.as_secs_f32()).min(1.0))) { return None; }
                }
                Some(v)
            };
            let Some(quiet) = hear(QUIET, SKIP, Step::Quiet) else { return Step::Idle };
            let hits = sh.clipped.load(Relaxed);
            let Some(speech) = hear(SPEECH, SKIP, Step::Speech) else { return Step::Idle };
            let a = advise(&quiet, &speech, sh.clipped.load(Relaxed).wrapping_sub(hits));
            let moved = match a { Advice::Set { mic, .. } if mic != 0.0 && real => platform::mic_volume_step(id.as_deref(), mic).unwrap_or(0.0), _ => 0.0 };
            Step::Done(a, moved)
        });
    }
    fn step_mic(&mut self, ctx: &egui::Context, id: Option<String>, d: f32) { self.spawn(ctx, Step::Quiet(0.0), move |_| Step::Moved(platform::mic_volume_step(id.as_deref(), d).unwrap_or(0.0))); }
}

impl App {
    /// Aplica o que a outra thread terminou, em qualquer aba.
    pub(super) fn tune_poll(&mut self) {
        if self.m.live.clip.load(Relaxed) { self.tune.over = Some(Instant::now()); }
        let end = { let mut r = self.tune.run.lock().unwrap(); if matches!(r.1, Step::Done(..) | Step::Moved(_)) { std::mem::replace(&mut r.1, Step::Idle) } else { return } };
        let c = &mut self.m.cfg;
        let was = Before { intensity: c.intensity, enabled: c.enabled, auto_volume: c.auto_volume, volume: c.voice_volume, all: true, mic: 0.0, id: c.mic_id.clone() };
        match end {
            Step::Done(Advice::Silent, _) => self.tune.note = Some("Não consegui separar sua voz do barulho. Fique em silêncio no começo e só depois fale, perto do microfone.".into()),
            Step::Done(Advice::Set { intensity, mic, voice }, moved) => {
                // um numero na barra, e nao o automatico: a pessoa ve o que mudou e continua dali
                let volume = crate::dsp::mix::volume_for(voice + moved);
                let mut s = story((was.intensity, (!was.auto_volume).then_some(was.volume)), (intensity, volume));
                (c.intensity, c.enabled, c.auto_volume, c.voice_volume) = (intensity, true, false, volume);
                s += if mic < 0.0 && moved < 0.0 { " Abaixei o microfone." } else if mic < 0.0 { " Afaste um pouco o microfone." } else if moved > 0.0 { " Aumentei o microfone." } else { "" };
                self.tune.undo = Some(Before { mic: moved, ..was });
                self.tune.note = Some(s);
                self.tune.over = None;
                self.m.changed();
            }
            Step::Moved(d) => {
                self.tune.over = None;
                if d == 0.0 { self.tune.note = Some("Não consegui mudar o volume. Afaste um pouco o microfone.".into()); }
                else if let Some(b) = self.tune.undo.as_mut().filter(|b| b.id == was.id) { b.mic += d; self.tune.note = Some("Abaixei o microfone mais um pouco.".into()); }
                else { self.tune.undo = Some(Before { all: false, mic: d, ..was }); self.tune.note = Some("Abaixei o volume do microfone. Fale e veja se parou.".into()); }
            }
            _ => {}
        }
    }
    /// A linha na aba Voz. Altura fixa: nada pula enquanto a pessoa fala.
    pub(super) fn tune_ui(&mut self, ui: &mut Ui, p: &Pal) {
        let (stopped, blocked, nomic, _) = self.m.trouble();
        let can = !(stopped || blocked || nomic || self.m.live.still.load(Relaxed));
        if !can && self.tune.busy() { self.tune.cancel(); }
        let step = self.tune.run.lock().unwrap().1;
        let over = self.tune.over.is_some_and(|t| t.elapsed() < Duration::from_secs(30));
        let undo = self.tune.undo.is_some() && self.tune.note.is_some();
        let (title, desc, label, bar) = match step {
            Step::Quiet(f) => ("Fique em silêncio", "Ouvindo o barulho do lugar.", "Cancelar", Some((0, f))),
            Step::Speech(f) => ("Agora fale normalmente", "Conte como foi o seu dia, na altura de sempre.", "Cancelar", Some((1, f))),
            _ if over => ("Sua voz está estourando", "Abaixo o volume do seu microfone no Windows?", "Abaixar", None),
            _ if undo => ("Ajustar para mim", self.tune.note.as_deref().unwrap_or(""), "Desfazer", None),
            _ => ("Ajustar para mim", self.tune.note.as_deref().unwrap_or("Fale por 10 segundos e eu acerto o filtro e o volume."), "Ajustar", None),
        };
        let w = ui.available_width();
        let (r, _) = ui.allocate_exact_size(vec2(w, 76.0), Sense::hover());
        let bw = 88.0;
        let tw = w - PAD * 2.0 - bw - 16.0;
        let t = galley(ui, title, theme::strong(14.0), if over && bar.is_none() { p.warn_fg } else { p.text }, tw, 1);
        let d = galley(ui, desc, theme::body(12.5), p.text2, tw, 3);
        let block = t.size().y + 1.0 + d.size().y + if bar.is_some() { 13.0 } else { 0.0 };
        let y = r.center().y - block / 2.0;
        let (dy, by) = (y + t.size().y + 1.0, y + block - 2.0);
        put(ui.painter(), pos2(r.left() + PAD, y), t);
        put(ui.painter(), pos2(r.left() + PAD, dy), d);
        if let Some((k, f)) = bar {
            let seg = (tw - 6.0) / 2.0;
            for i in 0..2 {
                let x = r.left() + PAD + i as f32 * (seg + 6.0);
                let bar = |to: f32, h: f32| Rect::from_min_max(pos2(x, by - h / 2.0), pos2(x + seg * to, by + h / 2.0));
                ui.painter().rect_filled(bar(1.0, 2.0), 1.0, p.field_line);
                let f = if i < k { 1.0 } else if i == k { f } else { 0.0 };
                if f > 0.0 { ui.painter().rect_filled(bar(f, 6.0), 3.0, p.on); }
            }
            ui.ctx().request_repaint_after(Duration::from_millis(80));
        } else if over { ui.ctx().request_repaint_after(Duration::from_secs(1)); }
        let b = Rect::from_min_size(pos2(r.right() - PAD - bw, r.center().y - 17.0), vec2(bw, 34.0));
        if !can { return button_off(ui, b, label, p.field, p.off_knob, p.line); }
        let (bg, fg, edge) = if over && bar.is_none() { (p.on, p.on_knob, p.on) } else { (p.field, p.text, p.field_line) };
        if !button(ui, Id::unique("ajustar-voz"), b, label, bg, fg, edge, p.focus) { return; }
        let (id, real) = (self.m.cfg.mic_id.clone(), !self.m.fake);
        if bar.is_some() { self.tune.cancel(); }
        else if over { if real { self.tune.step_mic(ui.ctx(), id, LESS); } else { self.tune.over = None; } }
        else if undo {
            if let Some(b) = self.tune.undo.take() {
                if b.mic != 0.0 && real { let (id, d) = (b.id, -b.mic); std::thread::spawn(move || platform::mic_volume_step(id.as_deref(), d)); }
                if b.all { (self.m.cfg.intensity, self.m.cfg.enabled, self.m.cfg.auto_volume, self.m.cfg.voice_volume) = (b.intensity, b.enabled, b.auto_volume, b.volume); self.m.changed(); }
                self.tune.note = Some("Voltou a ser como era antes.".into());
            }
        } else {
            // o teste de voz tocaria no meio da medida
            if (1..=3).contains(&self.m.sh.test_state.load(Relaxed)) { self.voice.stop(self.m.sh, Instant::now()); }
            self.m.sh.listen.store(0, Relaxed);
            self.tune.listen(ui.ctx(), self.m.sh, id, real);
        }
        ui.ctx().request_repaint_after(Duration::from_millis(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Metade das leituras com voz, metade nas pausas.
    fn fala(voz: f32, ruido: f32) -> Vec<f32> { (0..240).map(|i| 10f32.powf(if i % 2 == 0 { voz } else { ruido } / 20.0)).collect() }
    #[test]
    fn conta_o_que_mudou() {
        assert_eq!(story((0.85, Some(1.0)), (0.78, 1.45)), "Pronto: filtro de 85 para 78 e volume de 100% para 145%.");
        assert_eq!(story((0.85, None), (0.85, 1.0)), "Pronto: filtro em 85 e volume em 100%.");
        assert_eq!(story((0.85, Some(1.0)), (0.85, 1.0)), "Já estava certo: filtro em 85 e volume em 100%.");
    }
    /// O valor da barra leva vozes baixas e altas a mesma altura, medido no misturador de verdade.
    #[test]
    fn volume_escolhido_iguala_as_vozes() {
        use crate::{dsp::mix::{volume_for, Mixer}, HOP};
        for l in [-42.0f32, -36.0, -30.0, -24.0, -18.0, -12.0] {
            let (v, a) = (volume_for(l), 10f32.powf(l / 20.0) * 2f32.sqrt());
            let (mut m, mut e, mut n) = (Mixer::new(), 0f32, 0);
            for k in 0..600 {
                let mut f: [f32; HOP] = std::array::from_fn(|i| ((k * HOP + i) as f32 * 0.03).sin() * a);
                m.process(&mut f, v, None, 0.0);
                if k > 400 { e += f.iter().map(|x| x * x).sum::<f32>(); n += HOP; }
            }
            let out = 10.0 * (e / n as f32).log10();
            println!("fala em {l} dBFS: barra em {:.0}%, sai em {out:.1}", v * 100.0);
            assert!((out + 18.0).abs() < 3.5, "{l}: {out}");
        }
    }
    fn lugar(d: f32) -> Vec<f32> { vec![10f32.powf(d / 20.0); 90] }
    #[test]
    fn conselhos() {
        let go = |voz, ruido, hits| advise(&lugar(ruido), &fala(voz, ruido), hits);
        let set = |a| match a { Advice::Set { intensity, mic, .. } => (intensity, mic), _ => panic!() };
        assert_eq!(set(go(-24.0, -70.0, 0)), (0.6, 0.0), "quarto silencioso");
        let v = [-52.0, -48.0, -44.0, -40.0, -36.0].map(|r| set(go(-24.0, r, 0)).0);
        assert!(v.windows(2).all(|w| w[1] > w[0]) && v[0] > 0.7 && v[4] < 1.0, "cada lugar tem o seu valor: {v:?}");
        assert_eq!(set(go(-26.0, -35.0, 0)), (1.0, 0.0), "barulho alto");
        assert_eq!(set(go(-9.0, -60.0, 9)), (0.6, -6.0), "estourando");
        assert!(matches!(go(-50.0, -80.0, 0), Advice::Set { mic, .. } if mic == 10.0), "microfone baixo");
        assert_eq!(go(-50.0, -50.0, 0), Advice::Silent, "nao falou");
        assert_eq!(advise(&[0.0; 50], &[0.0; 50], 0), Advice::Silent, "microfone sem som");
        assert_eq!(advise(&[], &[f32::NAN], 0), Advice::Silent);
    }
}
