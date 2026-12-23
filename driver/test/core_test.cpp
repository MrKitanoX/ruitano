// Testes do nucleo em modo usuario: cable_core.h puro, sem kernel. Cada buffer tem guardas nas duas pontas.
#include <windows.h>
#include <mmreg.h>
#include <mmsystem.h>
#include <stdio.h>
#include <math.h>
#include <vector>
#include <random>
#include "../cable_core.h"
using namespace nitido;

static int g_fail = 0, g_checks = 0;
#define CHECK(x) do { ++g_checks; if (!(x)) { ++g_fail; printf("FALHOU linha %d: %s\n", __LINE__, #x); } } while (0)

struct Buf {
    static constexpr size_t G = 64;
    std::vector<u8> m;
    Buf(u32 frames, Format f) : m(frames * f.FrameBytes() + 2 * G, 0xA5) { memset(p(), 0, m.size() - 2 * G); }
    u8* p() { return m.data() + G; }
    bool ok() { for (size_t i = 0; i < G; ++i) if (m[i] != 0xA5 || m[m.size() - 1 - i] != 0xA5) return false; return true; }
};
static float AsF(u32 b) { float f; memcpy(&f, &b, 4); return f; }
static u32 AsB(float f) { u32 b; memcpy(&b, &f, 4); return b; }
static Stream Mk(Buf& b, u32 frames, Format f, u32 period, bool run) { return { b.p(), frames, period, f, 0, true, run }; }

static void Conversions()
{
    for (int s = -32768; s <= 32767; ++s) {
        CHECK(Q31ToS16(S16ToQ31((short)s)) == s);
        CHECK(fabs(AsF(Q31ToF32(S16ToQ31((short)s))) - s / 32768.0) < 1e-7);
        CHECK(Q31ToS16(F32ToQ31(AsB((float)(s / 32768.0)))) == s);
    }
    std::mt19937 rng(1);
    double worst = 0;
    for (int i = 0; i < 2000000; ++i) {
        const float x = (float)((double)rng() / 2147483648.0 - 1.0) * (float)pow(2.0, -(double)(rng() % 24));
        const double y = AsF(Q31ToF32(F32ToQ31(AsB(x))));
        worst = max(worst, fabs(y - x));
    }
    CHECK(worst <= 1.3e-7);
    printf("  float->Q31->float: erro maximo %.2e\n", worst);
    CHECK(F32ToQ31(AsB(1.0f)) == 0x7FFFFFFF);
    CHECK(F32ToQ31(AsB(-1.0f)) == (i32)0x80000000);
    CHECK(F32ToQ31(AsB(50.0f)) == 0x7FFFFFFF);
    CHECK(F32ToQ31(0x7F800000) == 0x7FFFFFFF && F32ToQ31(0xFF800000) == (i32)0x80000000);
    CHECK(F32ToQ31(0x7FC00000) == 0 && F32ToQ31(0xFFFFFFFF) == 0);
    CHECK(F32ToQ31(1) == 0 && F32ToQ31(0x80000000) == 0);
    CHECK(AsF(Q31ToF32((i32)0x80000000)) == -1.0f && AsF(Q31ToF32(0x7FFFFFFF)) < 1.0f);
    // Qualquer padrao de bits: nada de comportamento estranho, sempre finito e dentro de +-1.
    for (int i = 0; i < 2000000; ++i) { const float y = AsF(Q31ToF32(F32ToQ31(rng()))); if (!(y >= -1 && y <= 1)) { CHECK(false); break; } }
}

static void Formats()
{
    auto mk = [](u32 ch, u32 rate, u32 bits, bool flt, bool ext) {
        WAVEFORMATEXTENSIBLE w = {};
        w.Format.wFormatTag = ext ? 0xFFFE : flt ? 3 : 1;
        w.Format.nChannels = (WORD)ch; w.Format.nSamplesPerSec = rate; w.Format.wBitsPerSample = (WORD)bits;
        w.Format.nBlockAlign = (WORD)(ch * bits / 8); w.Format.nAvgBytesPerSec = rate * w.Format.nBlockAlign;
        w.Format.cbSize = ext ? 22 : 0; w.Samples.wValidBitsPerSample = (WORD)bits;
        w.SubFormat = { flt ? 3u : 1u, 0, 0x10, { 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71 } };
        return w;
    };
    Format f;
    for (u32 ch = 1; ch <= 2; ++ch) for (int ext = 0; ext < 2; ++ext) {
        auto a = mk(ch, 48000, 16, false, ext != 0), b = mk(ch, 48000, 32, true, ext != 0);
        const size_t n = ext ? 40 : 18;
        CHECK(ParseWaveFormat(&a, n, &f) && f.channels == ch && f.sample == Sample::S16);
        CHECK(ParseWaveFormat(&b, n, &f) && f.channels == ch && f.sample == Sample::F32);
        CHECK(!ParseWaveFormat(&a, n - 1, &f));
    }
    auto bad = [&](WAVEFORMATEXTENSIBLE w) { return !ParseWaveFormat(&w, sizeof w, &f); };
    CHECK(bad(mk(2, 44100, 16, false, true))); CHECK(bad(mk(2, 48000, 24, false, true))); CHECK(bad(mk(2, 48000, 32, false, true)));
    CHECK(bad(mk(0, 48000, 16, false, false))); CHECK(bad(mk(3, 48000, 16, false, true))); CHECK(bad(mk(8, 48000, 32, true, true)));
    auto w = mk(2, 48000, 16, false, true); w.Format.nBlockAlign = 0; CHECK(bad(w));
    w = mk(2, 48000, 16, false, true); w.SubFormat.Data4[7] = 0; CHECK(bad(w));
    w = mk(2, 48000, 16, false, true); w.Format.cbSize = 0; CHECK(bad(w));
    CHECK(!ParseWaveFormat(nullptr, 100, &f));
    std::mt19937 rng(7);
    for (int i = 0; i < 300000; ++i) { u8 b[40]; for (u8& x : b) x = (u8)rng(); size_t n = rng() % 41; if (ParseWaveFormat(b, n, &f)) CHECK(f.FrameBytes() >= 2 && f.FrameBytes() <= 8); }
}

static void Sizes()
{
    for (u32 ch = 1; ch <= 2; ++ch) for (Sample s : { Sample::S16, Sample::F32 }) for (u32 parts = 0; parts <= 2; ++parts)
        for (u32 req : { 0ul, 1ul, 7ul, 960ul, 3839ul, 3840ul, 3841ul, 7680ul, 1000003ul, 0xFFFFFFFFul }) {
            const Format f = { ch, s };
            const u32 n = PickBufferFrames(req, f, parts);
            CHECK(n >= kMinPeriodFrames && n <= kMaxBufferFrames && n % (parts ? parts : 1) == 0);
            CHECK(n * f.FrameBytes() >= min(req, kMaxBufferFrames * f.FrameBytes()));
        }
    CHECK(PickBufferFrames(3840, { 2, Sample::S16 }, 2) == 960);
}

static void Clock()
{
    CHECK(TicksToFrames(10000000, 10000000) == 48000);
    CHECK(TicksToFrames(5, 0) == 0);
    CHECK(TicksToFrames(10000000ull * 86400 * 3650, 10000000) == 48000ull * 86400 * 3650);   // 10 anos ligado
    for (u64 q : { 10000000ull, 3579545ull, 24000000ull, 3000000000ull }) {
        u64 prev = 0;
        for (u64 t = 0; t < 400000; t += 97) { const u64 f = TicksToFrames(t, q); CHECK(f >= prev); prev = f; }
    }
    CHECK(FramesToHundredNs(480) == 100000 && FramesToHundredNs(0) == 2500);
}

// O produtor escreve so na metade recem-avisada e o consumidor le so a metade recem-avisada, como o motor de
// audio do Windows. O sinal e um contador; do outro lado tem de sair a mesma sequencia, sem falta nem repeticao.
static void EndToEnd(Format fr, Format fc, u32 bufR, u32 bufC, u32 seed)
{
    Buf r(bufR, fr), c(bufC, fc);
    const u32 pR = bufR / 2, pC = bufC / 2;
    std::mt19937 rng(seed);
    u32 next = 1;
    auto put = [&](u32 at) {
        for (u32 i = 0; i < pR; ++i, ++next) {
            const short v = (short)(1 + next % 30000);
            u8* p = r.p() + (at + i) * fr.FrameBytes();
            for (u32 k = 0; k < fr.channels; ++k) if (fr.sample == Sample::S16) ((short*)p)[k] = v; else ((float*)p)[k] = v / 32768.0f;
        }
    };
    put(0); put(pR);
    Cable cab = { Mk(r, bufR, fr, pR, false), Mk(c, bufC, fc, pC, false), 1000 };
    cab.render.running = cab.capture.running = true;
    u64 now = 1000, halfR = 0, halfC = 0;
    u32 expect = 0, got = 0, silence = 0;
    while (now < 48000 * 20) {
        const u32 step = 1 + rng() % min(min(pR, pC), 60ul);
        // Nunca pula duas fronteiras: o timer acorda na proxima.
        now += min(step, NextWait(cab));
        const u32 who = Advance(cab, now);
        if (who & kNotifyRender) { put((u32)(halfR % 2) * pR); ++halfR; }
        if (who & kNotifyCapture) {
            const u8* p = c.p() + (halfC % 2) * pC * fc.FrameBytes();
            for (u32 i = 0; i < pC; ++i, p += fc.FrameBytes()) for (u32 k = 0; k < fc.channels; ++k) {
                const int v = fc.sample == Sample::S16 ? ((short*)p)[k] : (int)lround(((float*)p)[k] * 32768.0);
                if (k == 0) { if (!v) { ++silence; continue; } ++expect; ++got; }
                if (v && v != (int)(1 + expect % 30000)) { CHECK(!"sequencia quebrada"); return; }
            }
            ++halfC;
        }
    }
    CHECK(silence == 0); CHECK(got > 48000 * 19); CHECK(r.ok() && c.ok());
}

static void Edges()
{
    const Format f = { 2, Sample::S16 };
    { // sem render: o microfone recebe silencio, mesmo com lixo antigo no buffer
        Buf c(960, f); memset(c.p(), 0x11, 960 * 4);
        Cable k = {}; k.render.fmt = f; k.capture = Mk(c, 960, f, 480, true);
        CHECK(Advance(k, 960) == kNotifyCapture);
        bool zero = true; for (int i = 0; i < 960 * 4; ++i) zero &= c.p()[i] == 0;
        CHECK(zero && c.ok());
    }
    { // app travado: toca uma vez e cala, nao repete em laco
        Buf r(960, f), c(960, f); memset(r.p(), 0x22, 960 * 4);
        Cable k = { Mk(r, 960, f, 480, true), Mk(c, 960, f, 480, true), 0 };
        Advance(k, 480); CHECK(c.p()[0] == 0x22); Advance(k, 960); Advance(k, 1440); CHECK(c.p()[0] == 0 && c.p()[1919] == 0 && c.p()[1920] == 0x22);
        Advance(k, 1920); CHECK(c.p()[1920] == 0);
    }
    { // atraso enorme (suspensao): posicao coerente, nada fora do buffer, silencio no que se perdeu
        Buf r(300, f), c(48000, f); memset(r.p(), 0x33, 300 * 4);
        Cable k = { Mk(r, 300, f, 150, true), Mk(c, 48000, f, 24000, true), 0 };
        const u64 far_ = 48000ull * 86400 * 365 + 17;
        CHECK(Advance(k, far_) == 3); CHECK(k.render.pos == far_ && k.capture.pos == far_);
        u32 n = 0; for (u32 i = 0; i < 48000; ++i) n += c.p()[i * 4] == 0x33;
        CHECK(n == 300 && r.ok() && c.ok());
        CHECK(Advance(k, far_) == 0 && Advance(k, 5) == 0);     // relogio parado ou para tras
    }
    { // mono -> estereo e estereo -> mono (media)
        const Format m = { 1, Sample::S16 }, s = { 2, Sample::F32 };
        Buf r(4, m), c(4, s); short* a = (short*)r.p(); a[0] = 1000; a[1] = -32768; a[2] = 32767;
        Cable k = { Mk(r, 4, m, 0, true), Mk(c, 4, s, 0, true), 0 }; Advance(k, 3);
        const float* o = (float*)c.p(); CHECK(o[0] == o[1] && o[0] == 1000 / 32768.0f && o[2] == -1.0f && o[4] == 32767 / 32768.0f);
        Buf r2(4, f), c2(4, m); short* b = (short*)r2.p(); b[0] = 1000; b[1] = 2000; b[2] = 32767; b[3] = 32767; b[4] = -32768; b[5] = -32768;
        Cable k2 = { Mk(r2, 4, f, 0, true), Mk(c2, 4, m, 0, true), 0 }; Advance(k2, 3);
        const short* q = (short*)c2.p(); CHECK(q[0] == 1500 && q[1] == 32767 && q[2] == -32768);
    }
    { // pausado: a posicao nao anda e o render nao e consumido
        Buf r(960, f); memset(r.p(), 0x44, 960 * 4);
        Cable k = {}; k.render = Mk(r, 960, f, 480, false); k.capture.fmt = f;
        CHECK(Advance(k, 5000) == 0 && k.render.pos == 0 && r.p()[0] == 0x44 && !AnyRunning(k));
    }
}

static void Fuzz()
{
    std::mt19937 rng(99);
    for (int it = 0; it < 3000; ++it) {
        const Format fr = { 1 + rng() % 2, rng() % 2 ? Sample::S16 : Sample::F32 }, fc = { 1 + rng() % 2, rng() % 2 ? Sample::S16 : Sample::F32 };
        const u32 nr = 1 + rng() % 2000, nc = 1 + rng() % 2000;
        Buf r(nr, fr), c(nc, fc);
        for (u32 i = 0; i < nr * fr.FrameBytes(); ++i) r.p()[i] = (u8)rng();
        Cable k = { Mk(r, nr, fr, rng() % 3 ? nr / 2 : 0, true), Mk(c, nc, fc, rng() % 3 ? nc / 2 : 0, true), rng() };
        u64 now = k.last;
        for (int j = 0; j < 60; ++j) {
            if (rng() % 8 == 0) k.render.running = !k.render.running;
            if (rng() % 8 == 0) k.capture.running = !k.capture.running;
            now += rng() % 4 ? rng() % 700 : rng() % 100000;
            Advance(k, now);
            const u32 w = NextWait(k);
            CHECK(w >= 1 && w <= kMaxWaitFrames && PositionBytes(k.render) < nr * fr.FrameBytes() && PositionBytes(k.capture) < nc * fc.FrameBytes());
        }
        CHECK(r.ok() && c.ok());
    }
}

int main()
{
    printf("conversoes\n"); Conversions();
    printf("formatos\n"); Formats();
    printf("tamanhos\n"); Sizes();
    printf("relogio\n"); Clock();
    printf("ponta a ponta\n");
    const Format all[] = { { 1, Sample::S16 }, { 2, Sample::S16 }, { 1, Sample::F32 }, { 2, Sample::F32 } };
    u32 seed = 1;
    for (auto a : all) for (auto b : all) { EndToEnd(a, b, 960, 960, seed++); EndToEnd(a, b, 960, 882, seed++); EndToEnd(a, b, 288, 4096, seed++); }
    printf("bordas\n"); Edges();
    printf("aleatorio\n"); Fuzz();
    printf("%d verificacoes, %d falhas\n", g_checks, g_fail);
    return g_fail != 0;
}
