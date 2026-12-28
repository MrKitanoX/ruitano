//! Janela do Nitido. Processo separado: existe so enquanto esta aberta.
mod ajuste;
mod ajustes;
mod fake;
mod host;
mod pads;
mod profiles;
mod raster;
mod state;
mod sys;
mod tabs;
mod tone;
mod theme;
mod update;
mod view;
mod inicio;
mod voice;
mod vozes;
mod widgets;
use egui::{self, vec2};
use state::Model;
use std::sync::atomic::Ordering::Relaxed;

pub const TITLE: &str = "RUITANO";
const WIDTH: f32 = 400.0;
/// A janela pequena.
const SMALL: egui::Vec2 = vec2(290.0, 154.0);

struct App {
    m: Model,
    height: f32,
    want: f32,
    /// altura util do monitor onde a janela esta, em pixels
    room: i32,
    tries: u8,
    asked: Option<std::time::Instant>,
    /// tamanho pedido neste quadro, em pontos; quem tem a janela aplica
    resize: Option<egui::Vec2>,
    hwnd: isize,
    bar: Option<(egui::Color32, bool)>,
    copied: Option<std::time::Instant>,
    /// medidor do ultimo quadro
    meter: Option<view::Meter>,
    voice: voice::VoiceTest,
    tune: ajuste::Tune,
    voices: vozes::Voices,
    start: inicio::Start,
    tab: tabs::Tab,
    pads: pads::Pads,
    /// altura da aba Voz: vale para todas, e a janela nao pula ao trocar
    base: f32,
    copied_cmd: Option<(String, std::time::Instant)>,
    license_failed: bool,
    /// perfil que esta para ser excluido ou (`true`) trocado pelos ajustes de agora
    sure: Option<(u32, bool)>,
    /// o que houve com a copia de seguranca: (deu errado?, texto)
    note: Option<(bool, String)>,
    update: update::Updater,
}

/// Pagina oficial. O pacote nao pode vir dentro do Nitido sem acordo com a VB-Audio.
pub const CABLE_SITE: &str = "https://vb-audio.com/Cable/";

pub fn run() {
    let sh = crate::shared::open();
    if !sys::single_window(sh.ui_alive.load(Relaxed)) { return; }
    let r = host::run(sh);
    sh.ui_alive.store(0, Relaxed);
    if let Err(e) = r { eprintln!("janela: {e}"); }
}

impl App {
    fn new(ctx: &egui::Context, sh: &'static crate::shared::Shared, fake: Option<fake::Fake>) -> Self {
        let mut voice = voice::VoiceTest::default();
        voice.seen = fake.as_ref().is_some_and(|f| f.testing());
        let mut tab = tabs::Tab::Voice;
        if let (true, Ok(n)) = (fake.is_some(), std::env::var("NITIDO_TAB")) { tab = tabs::TABS[n.parse::<usize>().unwrap_or(0).min(tabs::TABS.len() - 1)].0; }
        if fake.is_some() && std::env::var("NITIDO_FAKE").is_ok_and(|f| f == "perfis") { tab = tabs::Tab::Profiles; }
        let up = update::Updater::default();
        if fake.is_some() && std::env::var("NITIDO_FAKE").is_ok_and(|f| f == "atualiza") { up.set(update::Stage::Found(crate::platform::update::example())); }
        let real = fake.is_none();
        let mut pads = pads::Pads::default();
        if fake.is_some() { pads.open(std::env::var("NITIDO_EDIT").ok().and_then(|n| n.parse().ok())); }
        let mut a = App { update: up, tab, pads, base: 0.0, copied_cmd: None, license_failed: false, sure: None, note: None, m: Model::new(ctx, sh, fake), height: 0.0, want: 0.0, room: 0, tries: 0, asked: None, resize: None, hwnd: 0, bar: None, copied: None, meter: None, voice, tune: Default::default(), voices: Default::default(), start: Default::default() };
        a.keep_old_voice();
        if real && a.m.cfg.check_updates { a.update.check(ctx, true); }
        a
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        theme::wear(&ctx, &self.m.cfg);
        let p = theme::pal(&ctx);
        let hwnd = self.hwnd;
        let hero = self.m.hero(p);
        if hwnd != 0 && self.bar != Some((hero.bg, p.dark)) {
            self.bar = Some((hero.bg, p.dark));
            let c = |c: egui::Color32| [c.r(), c.g(), c.b()];
            sys::paint_titlebar(hwnd, c(hero.bg), c(hero.fg), p.dark);
        }
        self.pads_poll(&ctx);
        self.tune_poll();
        if self.m.cfg.compact {
            self.small_ui(ui, p, &hero);
            return self.fit(&ctx, hwnd, SMALL);
        }
        // Ctrl+Tab anda pelas abas, como no navegador
        let turn = ctx.input_mut(|i| if i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, egui::Key::Tab) { -1 } else { i.consume_key(egui::Modifiers::CTRL, egui::Key::Tab) as i32 });
        if turn != 0 && self.pads.idle() {
            let n = tabs::TABS.len() as i32;
            let at = tabs::TABS.iter().position(|t| t.0 == self.tab).unwrap_or(if self.tab == tabs::Tab::About { n as usize - 1 } else { 0 }) as i32;
            self.go(tabs::TABS[(at + turn).rem_euclid(n) as usize].0);
        }
        self.tab_bar(ui, p, &hero);
        let full = ui.available_height();
        let tab = self.tab;
        let id = egui::Id::unique(("rolagem", tab));
        let fits = ctx.data(|d| d.get_temp::<f32>(id)).is_none_or(|h| h <= full + 1.0);
        let out = egui::ScrollArea::vertical().id_salt(id).auto_shrink(false)
            .scroll_bar_visibility(if fits { egui::scroll_area::ScrollBarVisibility::AlwaysHidden } else { egui::scroll_area::ScrollBarVisibility::AlwaysVisible })
            .show(ui, |ui| { self.contents(ui, p, &hero); ui.min_rect().height() });
        let h = out.inner.ceil();
        if ctx.data(|d| d.get_temp::<f32>(id)) != Some(h) { ctx.data_mut(|d| d.insert_temp(id, h)); ctx.request_repaint(); }
        if tab == tabs::Tab::Voice { self.base = h + tabs::BAR; }
        self.fit(&ctx, hwnd, vec2(WIDTH, if self.base > 0.0 { self.base } else { 720.0 }));
    }

    /// A janela tem a altura do conteudo, ate o limite da tela.
    fn fit(&mut self, ctx: &egui::Context, hwnd: isize, to: egui::Vec2) {
        if hwnd == 0 { return; }
        let (now, h) = (ctx.content_rect().height(), to.y);
        // foi para um monitor menor, ou a barra de tarefas mudou de lugar
        let room = sys::work_area(hwnd).map_or(0, |(w, _)| w[3] - w[1]);
        if h != self.height || room != self.room { (self.height, self.room, self.tries) = (h, room, 6); }
        else if (now - self.want).abs() < 1.5 && (ctx.content_rect().width() - to.x).abs() < 1.5 { self.tries = 5; return; }
        // arrastar a janela na hora do ajuste faz o Windows ignorar o pedido: repete algumas vezes
        if self.tries == 0 { return; }
        let wait = std::time::Duration::from_millis(400);
        if self.tries < 6 && self.asked.is_some_and(|t| t.elapsed() < wait) { return ctx.request_repaint_after(wait); }
        self.tries -= 1;
        self.asked = Some(std::time::Instant::now());
        let k = ctx.pixels_per_point();
        self.want = h;
        if let Some((work, win)) = sys::work_area(hwnd) {
            let chrome = (win[3] - win[1]) as f32 - now * k;
            self.want = h.min(((work[3] - work[1]) as f32 - chrome) / k);
            let height = self.want * k + chrome;
            if win[1] as f32 + height > work[3] as f32 { sys::move_to(hwnd, win[0], (work[3] as f32 - height).max(work[1] as f32) as i32); }
        }
        self.resize = Some(vec2(to.x, self.want));
        ctx.request_repaint_after(wait);
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use egui::{pos2, Event, Modifiers, PointerButton, Pos2, RawInput, Rect};

    fn frame(ctx: &egui::Context, app: &mut App, events: Vec<Event>) {
        let input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(WIDTH, 900.0))), events, focused: true, ..Default::default() };
        let _ = ctx.run_ui(input, |ui| {
            let p = theme::pal(ui.ctx());
            let h = app.m.hero(p);
            app.contents(ui, p, &h);
        });
    }
    /// Clica no botao com este nome, onde quer que ele esteja: o mesmo nome que o leitor de tela fala.
    fn press(ctx: &egui::Context, app: &mut App, name: &str) {
        ctx.enable_accesskit();
        let mut at = None;
        for _ in 0..2 {
            let input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(WIDTH, 4000.0))), focused: true, ..Default::default() };
            let out = ctx.run_ui(input, |ui| { let p = theme::pal(ui.ctx()); let h = app.m.hero(p); app.contents(ui, p, &h); });
            at = out.platform_output.accesskit_update.and_then(|u| u.nodes.iter().find(|n| n.1.label() == Some(name)).and_then(|n| n.1.bounds()));
        }
        ctx.disable_accesskit();
        let b = at.unwrap_or_else(|| panic!("nao ha botao {name:?}"));
        let c = pos2((b.x0 + b.x1) as f32 / 2.0, (b.y0 + b.y1) as f32 / 2.0);
        let e = |pressed| Event::PointerButton { pos: c, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        for ev in [vec![Event::PointerMoved(c)], vec![e(true)], vec![e(false)], vec![]] {
            let input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(WIDTH, 4000.0))), events: ev, focused: true, ..Default::default() };
            let _ = ctx.run_ui(input, |ui| { let p = theme::pal(ui.ctx()); let h = app.m.hero(p); app.contents(ui, p, &h); });
        }
        frame(ctx, app, vec![]);
    }
    fn click(ctx: &egui::Context, app: &mut App, x: f32, y: f32) {
        let b = |pressed| Event::PointerButton { pos: pos2(x, y), button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        frame(ctx, app, vec![Event::PointerMoved(pos2(x, y))]);
        frame(ctx, app, vec![b(true)]);
        frame(ctx, app, vec![b(false)]);
        frame(ctx, app, vec![]);
    }

    /// Mouse de ponta a ponta sem abrir janela: cada clique muda a memoria que o motor le.
    #[test]
    fn mouse_muda_o_que_o_motor_le() {
        std::env::set_var("NITIDO_INSTANCE", format!("teste-ui-{}", std::process::id()));
        std::env::set_var("NITIDO_FAKE", "1");
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let sh = crate::shared::open();
        let mut app = App::new(&ctx, sh, fake::Fake::from_env());
        for _ in 0..100 { // espera as listas da outra thread
            if app.m.live.lists.lock().unwrap().ready { break; }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        frame(&ctx, &mut app, vec![]);
        frame(&ctx, &mut app, vec![]);
        assert_ne!(sh.ui_alive.load(Relaxed), 0);
        click(&ctx, &mut app, 340.0, 37.0);
        assert_eq!(sh.enabled.load(Relaxed), 0, "chave principal");
        click(&ctx, &mut app, 340.0, 37.0);
        assert_eq!(sh.enabled.load(Relaxed), 1);
        click(&ctx, &mut app, 30.0, 235.0);
        assert_eq!(crate::shared::getf(&sh.intensity), 0.0, "comeco da barra");
        click(&ctx, &mut app, 370.0, 235.0);
        assert_eq!(crate::shared::getf(&sh.intensity), 1.0, "fim da barra");
        click(&ctx, &mut app, 370.0, 312.0);
        assert_eq!(sh.voice_gain(), 4.0, "volume da voz no maximo");
        assert_eq!(crate::shared::getf(&sh.intensity), 1.0, "uma barra nao mexe na outra");
        for _ in 0..40 { frame(&ctx, &mut app, vec![]); }
        click(&ctx, &mut app, 300.0, 312.0);
        assert!(sh.voice_gain() > 2.0);
        click(&ctx, &mut app, 300.0, 312.0);
        assert_eq!(sh.voice_gain(), 1.0, "dois cliques voltam para 100%");
        click(&ctx, &mut app, 350.0, 375.0);
        assert_eq!(sh.auto_volume.load(Relaxed), 1, "volume automatico");
        for _ in 0..40 { frame(&ctx, &mut app, vec![]); }
        click(&ctx, &mut app, 370.0, 312.0);
        assert_eq!((sh.auto_volume.load(Relaxed), sh.voice_gain()), (0, 4.0), "mexer na barra volta ao volume escolhido a mao");
        app.go(tabs::Tab::Settings);
        frame(&ctx, &mut app, vec![]);
        click(&ctx, &mut app, 200.0, 104.0);
        assert_eq!(sh.echo.load(Relaxed), 1, "eco");
        app.go(tabs::Tab::Voice);
        frame(&ctx, &mut app, vec![]);
        click(&ctx, &mut app, 200.0, 594.0); // abre a lista de microfones
        click(&ctx, &mut app, 200.0, 727.0); // terceiro item
        assert_eq!(app.m.cfg.mic_id.as_deref(), Some("b"), "microfone");
        assert!(!egui::Popup::is_any_open(&ctx), "a lista fecha depois da escolha");
        assert_eq!(sh.test_start.load(Relaxed), 0);
        click(&ctx, &mut app, 334.0, 442.0);
        assert_eq!((sh.test_start.load(Relaxed), sh.test_stop.load(Relaxed)), (1, 0), "testar");
        sh.test_state.store(1, Relaxed);
        frame(&ctx, &mut app, vec![]);
        click(&ctx, &mut app, 334.0, 442.0);
        assert_eq!((sh.test_start.load(Relaxed), sh.test_stop.load(Relaxed)), (1, 1), "parar");
        sh.test_state.store(0, Relaxed);
        click(&ctx, &mut app, 334.0, 498.0);
        assert_eq!(sh.listen.load(Relaxed), 1, "ouvir ao vivo");
        click(&ctx, &mut app, 334.0, 498.0);
        assert_eq!(sh.listen.load(Relaxed), 0, "parar de ouvir");
        // timbre: preset, controle, comparar e desfazer
        app.go(tabs::Tab::Tone);
        frame(&ctx, &mut app, vec![]);
        click(&ctx, &mut app, 100.0, 210.0);
        assert_eq!((sh.tone(), app.m.cfg.tone.as_str()), ((3, crate::dsp::timbre::PRESETS[3].eq), "locutor"), "locutor");
        click(&ctx, &mut app, 334.0, 300.0);
        assert_eq!((sh.test_start.load(Relaxed), sh.test_loop.load(Relaxed)), (2, 1), "comparar");
        sh.test_state.store(3, Relaxed);
        frame(&ctx, &mut app, vec![]);
        click(&ctx, &mut app, 60.0, 130.0);
        assert_eq!((sh.tone(), sh.test_stop.load(Relaxed)), ((0, [0.0; 3]), 1), "natural, sem parar de tocar");
        click(&ctx, &mut app, 334.0, 300.0);
        assert_eq!(sh.test_stop.load(Relaxed), 2, "parar");
        sh.test_state.store(0, Relaxed);
        click(&ctx, &mut app, 370.0, 444.0);
        assert_eq!(sh.tone().1, [12.0, 0.0, 0.0], "grave no maximo");
        click(&ctx, &mut app, 330.0, 39.0);
        assert_eq!(sh.tone().1, [0.0; 3], "desfazer");
        // abas: efeito, editor de som, atalhos e sobre
        app.go(tabs::Tab::Effects);
        frame(&ctx, &mut app, vec![]);
        press(&ctx, &mut app, "Feminina");
        assert_eq!(sh.effect.load(Relaxed), 12, "feminina");
        press(&ctx, &mut app, "Robô");
        assert_eq!(sh.effect.load(Relaxed), 5, "robo");
        press(&ctx, &mut app, "Normal");
        assert_eq!((sh.effect.load(Relaxed), app.m.cfg.effect.as_str()), (0, "robo"), "normal guarda a escolha");
        // vozes da pessoa: cria, muda, troca, copia o codigo de um amigo e exclui
        press(&ctx, &mut app, "Nova voz");
        assert_eq!((sh.effect.load(Relaxed), app.m.cfg.effect.as_str(), app.m.board.voices.len()), (18, "minha", 1));
        app.m.cfg.my_voice[0] = 12.0;
        app.m.board.voices[0].set[0] = 12.0;
        app.m.changed();
        press(&ctx, &mut app, "Nova voz");
        assert_eq!((app.m.board.voices.len(), sh.mine()[0], app.m.board.voices[1].name.as_str()), (2, 0.0, "Voz nova 2"));
        press(&ctx, &mut app, "Voz nova");
        assert_eq!(sh.mine(), [12.0, 0.0, 0.0, 0.0, 0.0], "a primeira continua como estava");
        app.voices.set_code(&crate::sons::voice_code(&[-3.0, 2.0, 0.5, 0.0, 0.0]).to_lowercase());
        press(&ctx, &mut app, "Trazer");
        assert_eq!((sh.mine(), app.m.board.voices.len()), ([-3.0, 2.0, 0.5, 0.0, 0.0], 3));
        press(&ctx, &mut app, "Excluir voz");
        press(&ctx, &mut app, "Excluir mesmo");
        assert_eq!((sh.effect.load(Relaxed), app.m.board.voices.len()), (0, 2));
        press(&ctx, &mut app, "Voz nova");
        assert_eq!((sh.effect.load(Relaxed), sh.mine()[0]), (18, 12.0));
        // apertar para falar
        app.go(tabs::Tab::Keys);
        frame(&ctx, &mut app, vec![]);
        click(&ctx, &mut app, 350.0, 115.0);
        assert_eq!((sh.push_talk.load(Relaxed), sh.talk()), (1, None), "ligado, mas sem tecla o microfone segue aberto");
        // perfis: guarda, muda tudo e volta com um clique
        app.go(tabs::Tab::Profiles);
        frame(&ctx, &mut app, vec![]);
        click(&ctx, &mut app, 200.0, 174.0);
        assert_eq!(app.m.board.profiles.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Jogo"]);
        let was = app.m.cfg.settings();
        app.m.cfg.wear(&Default::default());
        app.m.changed();
        frame(&ctx, &mut app, vec![]);
        assert_eq!((sh.push_talk.load(Relaxed), sh.effect.load(Relaxed)), (0, 0));
        click(&ctx, &mut app, 340.0, 240.0);
        assert_eq!((app.m.cfg.settings() == was, sh.push_talk.load(Relaxed), sh.effect.load(Relaxed), sh.mine()[0]), (true, 1, 18, 12.0));
        assert_eq!(app.m.cfg.mic_id.as_deref(), Some("b"), "o microfone nao muda");
        app.m.cfg.push_talk = false;
        app.m.cfg.effect = "robo".into();
        // faixa do efeito na aba Voz, logo abaixo do topo (174 + 30)
        app.m.cfg.effect_on = true;
        app.m.changed();
        app.go(tabs::Tab::Voice);
        frame(&ctx, &mut app, vec![]);
        assert_eq!(sh.effect.load(Relaxed), 5);
        click(&ctx, &mut app, 340.0, 204.0);
        assert_eq!((sh.effect.load(Relaxed), app.m.cfg.effect.as_str()), (0, "robo"), "tirar pela aba Voz");
        // busca e favoritos
        app.m.board.pads = ["Buzina", "Risada", "Aplausos", "Tambores"].iter().enumerate().map(|(i, n)| crate::sons::Pad { id: i as u32 + 1, name: n.to_string(), secs: 2.0, ..Default::default() }).collect();
        app.go(tabs::Tab::Cast);
        frame(&ctx, &mut app, vec![]);
        let top = 78.0 + 65.0 + 57.0 + 1.0 + 117.0 + 58.0;
        press(&ctx, &mut app, "Favorito Risada");
        assert!(app.m.board.pads[1].fav, "estrela do segundo");
        assert_eq!(app.m.board.shown("")[0], 2);
        press(&ctx, &mut app, "Favorito Risada");
        assert!(!app.m.board.pads[1].fav, "agora ele e o primeiro");
        click(&ctx, &mut app, 200.0, top + 18.0);
        frame(&ctx, &mut app, vec![Event::Text("tamb".into())]);
        assert_eq!(app.m.board.shown(app.pads.query()), [4]);
        click(&ctx, &mut app, WIDTH - 24.0 - 19.0, top + 18.0);
        assert_eq!(app.pads.query(), "", "o X limpa");
        app.m.board.pads = vec![crate::sons::Pad { id: 4, name: "Oi".into(), file: "x.wav".into(), ..Default::default() }];
        for t in [tabs::Tab::Keys, tabs::Tab::Settings, tabs::Tab::About, tabs::Tab::Cast] { app.go(t); frame(&ctx, &mut app, vec![]); }
        app.pads.open(Some(4));
        frame(&ctx, &mut app, vec![]);
        click(&ctx, &mut app, 260.0, 134.0);
        frame(&ctx, &mut app, vec![Event::Text(" gente".into())]);
        assert_eq!(app.m.board.pads[0].name, "Oi gente");
        app.m.board.pads[0].secs = 10.0;
        let ouve = |app: &App| app.m.board.pads[0].clip();
        frame(&ctx, &mut app, vec![]);
        let drag = |app: &mut App, a: f32, b: f32, y: f32| {
            let m = |pressed, x| Event::PointerButton { pos: pos2(x, y), button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            frame(&ctx, app, vec![Event::PointerMoved(pos2(a, y))]);
            frame(&ctx, app, vec![m(true, a)]);
            for k in 1..=4 { frame(&ctx, app, vec![Event::PointerMoved(pos2(a + (b - a) * k as f32 / 4.0, y))]); }
            frame(&ctx, app, vec![m(false, b)]);
            frame(&ctx, app, vec![]);
        };
        let y = 320.0; // meio do desenho do som
        drag(&mut app, 31.0, 200.0, y);
        assert!((ouve(&app).0 - 5.0).abs() < 0.1 && ouve(&app).1 == 10.0, "comeco no meio: {:?}", ouve(&app));
        drag(&mut app, 369.0, 285.0, y);
        assert!((ouve(&app).1 - 7.5).abs() < 0.1, "fim em 7,5: {:?}", ouve(&app));
        // barra de pular
        app.pads.leave();
        sh.playing[2].store(4, Relaxed);
        sh.playing_at[2].store(55, Relaxed);
        frame(&ctx, &mut app, vec![]);
        frame(&ctx, &mut app, vec![]);
        // botao "Aplicar efeito no que eu transmito", logo abaixo do som do aplicativo
        assert_eq!(sh.cast_fx.load(Relaxed), 0);
        drag(&mut app, 200.0, 200.0, 78.0 + 65.0 + 28.0);
        assert_eq!(sh.cast_fx.load(Relaxed), 1, "o efeito vale para o que transmite");
        drag(&mut app, 200.0, 200.0, 78.0 + 65.0 + 28.0);
        assert_eq!(sh.cast_fx.load(Relaxed), 0);
        drag(&mut app, 100.0, 60.0, 78.0 + 58.0 + 65.0 + 41.0 + 57.0 + 117.0);
        assert!(sh.playing_at[2].load(Relaxed) < 15, "pulou para {}", sh.playing_at[2].load(Relaxed));
        sh.playing[2].store(0, Relaxed);
        app.go(tabs::Tab::Voice);
        frame(&ctx, &mut app, vec![]);
        let gen = sh.config_gen.load(Relaxed);
        app.m.close();
        assert_eq!(sh.ui_alive.load(Relaxed), 0);
        assert_eq!(sh.config_gen.load(Relaxed), gen + 1, "salvou ao fechar");
        assert_eq!(crate::config::Config::load().mic_id.as_deref(), Some("b"));

        // sem permissao para gravar: avisa, guarda o que falta e grava quando der
        let arq = crate::config::Config::path();
        let _ = std::fs::remove_file(&arq);
        std::fs::create_dir_all(&arq).unwrap(); // uma pasta no lugar do arquivo: a troca de nome falha
        let gen = sh.config_gen.load(Relaxed);
        app.m.cfg.mic_id = Some("c".into());
        app.m.changed();
        app.m.close();
        assert!(app.m.save_failed());
        assert_eq!(sh.config_gen.load(Relaxed), gen, "o motor nao rele o que nao foi salvo");
        sh.enabled.store(0, Relaxed); // a bandeja desliga o filtro enquanto isso
        app.m.sync();
        std::fs::remove_dir(&arq).unwrap();
        app.m.close();
        assert!(!app.m.save_failed());
        let c = crate::config::Config::load();
        assert_eq!((c.mic_id.as_deref(), c.enabled, sh.config_gen.load(Relaxed)), (Some("c"), false, gen + 1));
        let _ = std::fs::remove_file(&arq); // a pasta e dividida com os outros testes
    }
}
