// Nucleo do cabo virtual. Sem dependencia do kernel: o mesmo codigo roda no .sys e nos testes em modo usuario.
//
// Os buffers circulares sao os que o PortCls entrega ao Windows (um do render, outro do capture).
// Uma linha do tempo unica, em quadros de 48 kHz contados desde o boot, move os dois: Advance(agora)
// processa o intervalo [ultimo, agora) de uma vez. O quadro que o render "toca" no instante T e o que
// o capture "grava" no instante T. Nao ha terceiro buffer, entao nao ha atraso extra nem deriva.
//
// Regras: sem ponto flutuante (float32 e convertido por bits), sem alocacao, e todo indice de memoria
// passa por "% frames". Quem chama serializa com uma trava.
#pragma once
#include <intrin.h>

namespace nitido {

using u8 = unsigned char;
using u16 = unsigned short;
using u32 = unsigned long;          // 32 bits no Windows, igual a ULONG
using i32 = long;
using u64 = unsigned long long;
using i64 = long long;
static_assert(sizeof(u32) == 4 && sizeof(u64) == 8, "tamanhos inesperados");

constexpr u32 kRate = 48000;
constexpr u32 kMinPeriodFrames = 144;       // 3 ms
constexpr u32 kMaxBufferFrames = kRate;     // 1 s: limita o trabalho feito com a trava segura
constexpr u32 kMaxWaitFrames = 480;         // acorda ao menos a cada 10 ms enquanto houver stream ativo

enum class Sample : u32 { S16, F32 };

struct Format {
    u32 channels;
    Sample sample;
    u32 FrameBytes() const { return channels * (sample == Sample::S16 ? 2u : 4u); }
};

// ---------------------------------------------------------------- formato

inline u16 Rd16(const u8* p) { return static_cast<u16>(p[0] | (p[1] << 8)); }
inline u32 Rd32(const u8* p) { return static_cast<u32>(p[0]) | (static_cast<u32>(p[1]) << 8) | (static_cast<u32>(p[2]) << 16) | (static_cast<u32>(p[3]) << 24); }

// Aceita WAVEFORMATEX ou WAVEFORMATEXTENSIBLE: 48 kHz, PCM 16 ou float 32, 1 ou 2 canais. "bytes" e o que
// existe de fato a partir de wfx; nada alem disso e lido.
inline bool ParseWaveFormat(const void* wfx, size_t bytes, Format* out)
{
    if (!wfx || bytes < 18) return false;
    const u8* p = static_cast<const u8*>(wfx);
    u32 tag = Rd16(p);
    const u32 channels = Rd16(p + 2), rate = Rd32(p + 4), avg = Rd32(p + 8), align = Rd16(p + 12), bits = Rd16(p + 14), extra = Rd16(p + 16);
    if (tag == 0xFFFE) {
        if (extra < 22 || bytes < 40) return false;
        const u32 valid = Rd16(p + 18);
        if (valid != 0 && valid != bits) return false;
        // SubFormat = {tag-0000-0010-8000-00AA00389B71}
        static const u8 tail[12] = { 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71 };
        for (u32 i = 0; i < 12; ++i) if (p[28 + i] != tail[i]) return false;
        tag = Rd32(p + 24);
    }
    Format f;
    if (tag == 1 && bits == 16) f.sample = Sample::S16;
    else if (tag == 3 && bits == 32) f.sample = Sample::F32;
    else return false;
    if (rate != kRate || channels < 1 || channels > 2) return false;
    f.channels = channels;
    if (align != f.FrameBytes() || avg != kRate * f.FrameBytes()) return false;
    *out = f;
    return true;
}

// ---------------------------------------------------------------- amostras (canonico: inteiro Q31)

// float32 IEEE (bits) -> Q31. NaN vira silencio, infinito e excesso saturam.
inline i32 F32ToQ31(u32 b)
{
    const u32 e = (b >> 23) & 0xFF, frac = b & 0x7FFFFF;
    const bool neg = (b >> 31) != 0;
    if (e == 0xFF && frac) return 0;
    if (e >= 127) return neg ? static_cast<i32>(0x80000000u) : 0x7FFFFFFF;
    if (e < 96) return 0;                       // abaixo de 2^-31
    const u32 m = frac | 0x800000;
    const u32 v = e >= 119 ? m << (e - 119) : m >> (119 - e);
    return neg ? -static_cast<i32>(v) : static_cast<i32>(v);
}

// Q31 -> bits de float32, truncando em direcao a zero (nunca passa de +-1,0).
inline u32 Q31ToF32(i32 v)
{
    if (v == 0) return 0;
    const u32 sign = v < 0 ? 0x80000000u : 0;
    const u32 a = v < 0 ? 0u - static_cast<u32>(v) : static_cast<u32>(v);
    unsigned long top;
    _BitScanReverse(&top, a);
    const u32 m = top >= 23 ? a >> (top - 23) : a << (23 - top);
    return sign | ((top + 96) << 23) | (m & 0x7FFFFF);
}

inline i32 S16ToQ31(short s) { return static_cast<i32>(static_cast<u32>(static_cast<u16>(s)) << 16); }

inline short Q31ToS16(i32 v)
{
    const i64 r = (static_cast<i64>(v) + 0x8000) >> 16;
    return static_cast<short>(r > 32767 ? 32767 : r);
}

struct Frame { i32 l, r; };

// Cada amostra e lida uma unica vez: o buffer e compartilhado com o modo usuario e pode mudar a qualquer momento.
inline Frame LoadFrame(const u8* p, const Format& f)
{
    Frame o;
    if (f.sample == Sample::S16) {
        const volatile short* s = reinterpret_cast<const volatile short*>(p);
        o.l = S16ToQ31(s[0]);
        o.r = f.channels == 2 ? S16ToQ31(s[1]) : o.l;
    } else {
        const volatile u32* s = reinterpret_cast<const volatile u32*>(p);
        o.l = F32ToQ31(s[0]);
        o.r = f.channels == 2 ? F32ToQ31(s[1]) : o.l;
    }
    return o;
}

inline void StoreFrame(u8* p, const Format& f, Frame v)
{
    if (f.channels == 1) v.l = static_cast<i32>((static_cast<i64>(v.l) + v.r) >> 1);
    if (f.sample == Sample::S16) {
        short* s = reinterpret_cast<short*>(p);
        s[0] = Q31ToS16(v.l);
        if (f.channels == 2) s[1] = Q31ToS16(v.r);
    } else {
        u32* s = reinterpret_cast<u32*>(p);
        s[0] = Q31ToF32(v.l);
        if (f.channels == 2) s[1] = Q31ToF32(v.r);
    }
}

// ---------------------------------------------------------------- relogio

// Contador de desempenho -> quadros. Divide antes de multiplicar: nao estoura nem com anos de uso.
inline u64 TicksToFrames(u64 ticks, u64 freq)
{
    return freq == 0 ? 0 : (ticks / freq) * kRate + (ticks % freq) * kRate / freq;
}

// Quadros -> unidades de 100 ns, para cima, com piso de 0,25 ms para nunca rearmar o timer em rajada.
inline i64 FramesToHundredNs(u32 frames)
{
    const i64 t = (static_cast<i64>(frames) * 625 + 2) / 3;
    return t < 2500 ? 2500 : t;
}

// ---------------------------------------------------------------- streams

struct Stream {
    u8* buf;            // nulo = sem buffer
    u32 frames;         // tamanho do buffer
    u32 period;         // quadros entre notificacoes; 0 = cliente sem evento
    Format fmt;
    u64 pos;            // quadros desde o ultimo STOP
    bool attached;
    bool running;
};

// Tamanho do buffer em quadros: atende ao pedido (com teto), multiplo de "notifications".
inline u32 PickBufferFrames(u32 requestedBytes, const Format& f, u32 notifications)
{
    const u32 parts = notifications ? notifications : 1;
    const u32 fb = f.FrameBytes();
    u32 n = requestedBytes / fb + ((requestedBytes % fb) != 0 ? 1 : 0);
    if (n > kMaxBufferFrames) n = kMaxBufferFrames;
    if (n < kMinPeriodFrames * parts) n = kMinPeriodFrames * parts;
    if (n % parts) n += parts - n % parts;      // parts e 1 ou 2 e o teto e par: nao passa do teto
    return n;
}

struct Cable {
    Stream render, capture;
    u64 last;           // ate onde a linha do tempo ja foi processada
};

enum : u32 { kNotifyRender = 1, kNotifyCapture = 2 };

inline bool Usable(const Stream& s) { return s.running && s.buf && s.frames; }

inline u32 Step(Stream& s, u64 n, u32 flag)
{
    if (!s.running) return 0;
    const u64 before = s.pos;
    s.pos += n;
    return s.period && s.pos / s.period != before / s.period ? flag : 0;
}

// Leva os dois streams ate "now" e devolve quem deve ser notificado.
inline u32 Advance(Cable& c, u64 now)
{
    if (now <= c.last) return 0;
    const u64 n = now - c.last;
    c.last = now;
    const bool r = Usable(c.render);
    // So as ultimas "frames" posicoes de cada buffer ainda valem. Se o timer atrasou mais que isso
    // (suspensao, depurador), o que se perdeu vira silencio em vez de repeticao.
    const u32 fromRender = !r ? 0 : n < c.render.frames ? static_cast<u32>(n) : c.render.frames;

    if (Usable(c.capture)) {
        const u32 m = n < c.capture.frames ? static_cast<u32>(n) : c.capture.frames;
        const u32 fbC = c.capture.fmt.FrameBytes(), fbR = c.render.fmt.FrameBytes();
        u32 w = static_cast<u32>((c.capture.pos + (n - m)) % c.capture.frames);
        u32 rd = r ? static_cast<u32>((c.render.pos + (n - m)) % c.render.frames) : 0;
        for (u32 i = 0; i < m; ++i) {
            Frame f = { 0, 0 };
            if (m - i <= fromRender) f = LoadFrame(c.render.buf + static_cast<size_t>(rd) * fbR, c.render.fmt);
            StoreFrame(c.capture.buf + static_cast<size_t>(w) * fbC, c.capture.fmt, f);
            if (++w == c.capture.frames) w = 0;
            if (r && ++rd == c.render.frames) rd = 0;
        }
    }
    // O trecho tocado vira silencio: se o app atrasar, o microfone cala em vez de repetir o ultimo pedaco.
    // O cliente so volta a escrever ali depois de avisado, e o aviso sai depois desta funcao.
    if (fromRender) {
        const u32 fb = c.render.fmt.FrameBytes();
        const u32 start = static_cast<u32>((c.render.pos + (n - fromRender)) % c.render.frames);
        const u32 first = fromRender < c.render.frames - start ? fromRender : c.render.frames - start;
        memset(c.render.buf + static_cast<size_t>(start) * fb, 0, static_cast<size_t>(first) * fb);
        memset(c.render.buf, 0, static_cast<size_t>(fromRender - first) * fb);
    }
    return Step(c.render, n, kNotifyRender) | Step(c.capture, n, kNotifyCapture);
}

inline bool AnyRunning(const Cable& c) { return c.render.running || c.capture.running; }

inline u32 FramesToEvent(const Stream& s)
{
    if (!s.running) return kMaxWaitFrames;
    if (s.period) return s.period - static_cast<u32>(s.pos % s.period);
    return s.frames >= 4 ? s.frames / 4 : kMaxWaitFrames;
}

// Quanto esperar ate o proximo Advance util.
inline u32 NextWait(const Cable& c)
{
    u32 a = FramesToEvent(c.render);
    const u32 b = FramesToEvent(c.capture);
    if (b < a) a = b;
    return a < kMaxWaitFrames ? a : kMaxWaitFrames;
}

// Posicao dentro do buffer circular, em bytes.
inline u32 PositionBytes(const Stream& s)
{
    return s.frames ? static_cast<u32>(s.pos % s.frames) * s.fmt.FrameBytes() : 0;
}

} // namespace nitido
