// Roda o codigo real do driver (adapter, cable, wave, topology) sobre um PortCls de mentira, em modo usuario.
// Relogio e timer sao falsos no teste deterministico e de verdade (threads) no teste de concorrencia.
#include "../nitido.h"
#include <stdio.h>
#include <math.h>
#include <atomic>
#include <map>
#include <mutex>
#include <string>
#include <thread>
#include <vector>
#include <random>

static int g_fail = 0; static long long g_checks = 0;
#define CHECK(x) do { ++g_checks; if (!(x)) { ++g_fail; printf("FALHOU linha %d: %s\n", __LINE__, #x); } } while (0)

// ---- kernel falso
static std::atomic<long> g_pool{0}, g_pages{0}, g_maps{0}, g_timers{0}, g_ports{0};
static std::atomic<int> g_failAlloc{-1};     // n-esima alocacao falha
static bool Deny() { int v = g_failAlloc.load(); while (v >= 0 && !g_failAlloc.compare_exchange_weak(v, v - 1)) {} return v == 0; }
// O operator delete global do driver tambem pega os "delete" deste teste: so conta o que saiu do pool.
static std::atomic<PVOID> g_live[256];
PVOID ExAllocatePool2(ULONG64 flags, SIZE_T n, ULONG)
{
    CHECK(flags == POOL_FLAG_NON_PAGED);
    if (Deny()) return nullptr;
    PVOID p = calloc(1, n); ++g_pool;
    for (auto& s : g_live) { PVOID e = nullptr; if (s.compare_exchange_strong(e, p)) return p; }
    abort();
}
void ExFreePoolWithTag(PVOID p, ULONG tag)
{
    CHECK(tag == NITIDO_TAG);
    for (auto& s : g_live) { PVOID e = p; if (s.compare_exchange_strong(e, nullptr)) { --g_pool; break; } }
    free(p);
}
static std::atomic<long long> g_now{1000000};
static bool g_real = false;
LARGE_INTEGER KeQueryPerformanceCounter(PLARGE_INTEGER f) { LARGE_INTEGER r; if (g_real) { if (f) QueryPerformanceFrequency(f); QueryPerformanceCounter(&r); } else { if (f) f->QuadPart = 10000000; r.QuadPart = g_now; } return r; }
LONG KeSetEvent(PKEVENT e, LONG, BOOLEAN) { return InterlockedIncrement(&e->sets); }

struct EX_TIMER { PEXT_CALLBACK cb; PVOID ctx; std::mutex m; std::atomic<long long> due{0}; std::atomic<bool> dead{false}; std::thread th; long fired = 0; };
static EX_TIMER* g_timer = nullptr;
static long long Now() { return KeQueryPerformanceCounter(nullptr).QuadPart; }
PEX_TIMER ExAllocateTimer(PEXT_CALLBACK cb, PVOID ctx, ULONG a)
{
    CHECK(a == EX_TIMER_HIGH_RESOLUTION);
    if (Deny()) return nullptr;
    ++g_timers; auto t = new EX_TIMER{ cb, ctx }; g_timer = t;
    if (g_real) t->th = std::thread([t] { while (!t->dead) { long long d = t->due; if (d && Now() >= d && t->due.compare_exchange_strong(d, 0)) t->cb(t, t->ctx); else YieldProcessor(); } });
    return t;
}
BOOLEAN ExSetTimer(PEX_TIMER t, LONGLONG due, LONGLONG period, PVOID) { CHECK(due < 0 && period == 0 && !t->dead); t->due = Now() - due; return FALSE; }
BOOLEAN ExCancelTimer(PEX_TIMER t, PVOID) { return t->due.exchange(0) != 0; }
BOOLEAN ExDeleteTimer(PEX_TIMER t, BOOLEAN c, BOOLEAN w, PVOID) { CHECK(c && w); t->due = 0; t->dead = true; if (t->th.joinable()) t->th.join(); delete t; --g_timers; g_timer = nullptr; return FALSE; }
static void RunFor(long long ticks) { const long long end = g_now + ticks; while (g_timer && g_timer->due && g_timer->due <= end) { g_now = g_timer->due.load(); g_timer->due = 0; ++g_timer->fired; g_timer->cb(g_timer, g_timer->ctx); } g_now = end; }

// ---- PortCls falso
struct FakePort final : IPort {
    LONG refs = 1; GUID cls; PUNKNOWN mini = nullptr;
    explicit FakePort(REFCLSID c) : cls(c) { ++g_ports; }
    NTSTATUS NTAPI QueryInterface(REFIID, PVOID*) override { return STATUS_NOT_IMPLEMENTED; }
    ULONG NTAPI AddRef() override { return ++refs; }
    ULONG NTAPI Release() override { ULONG n = --refs; if (!n) { if (mini) mini->Release(); --g_ports; delete this; } return n; }
    NTSTATUS NTAPI Init(PVOID, PVOID, PUNKNOWN m, PUNKNOWN, PRESOURCELIST) override { if (Deny()) return STATUS_UNSUCCESSFUL; return m->QueryInterface(cls == CLSID_PortWaveRT ? IID_IMiniportWaveRT : IID_IMiniportTopology, (PVOID*)&mini); }
};
static std::map<std::wstring, FakePort*> g_subs; static int g_links = 0; static IAdapterPowerManagement* g_power = nullptr;
static DRIVER_ADD_DEVICE* g_add; static PCPFNSTARTDEVICE g_start;
NTSTATUS PcInitializeAdapterDriver(PDRIVER_OBJECT, PUNICODE_STRING, DRIVER_ADD_DEVICE* a) { g_add = a; return 0; }
NTSTATUS PcAddAdapterDevice(PDRIVER_OBJECT, PDEVICE_OBJECT, PCPFNSTARTDEVICE s, ULONG n, ULONG x) { CHECK(n == 4 && x == 0); g_start = s; return 0; }
NTSTATUS PcNewPort(PPORT* p, REFCLSID c) { if (Deny()) return STATUS_INSUFFICIENT_RESOURCES; *p = new FakePort(c); return 0; }
NTSTATUS PcRegisterSubdevice(PDEVICE_OBJECT, PWSTR n, PUNKNOWN u) { if (Deny()) return STATUS_UNSUCCESSFUL; u->AddRef(); g_subs[n] = (FakePort*)u; return 0; }
NTSTATUS PcRegisterPhysicalConnection(PDEVICE_OBJECT, PUNKNOWN a, ULONG pa, PUNKNOWN b, ULONG pb)
{
    if (Deny()) return STATUS_UNSUCCESSFUL;
    auto flow = [](PUNKNOWN u, ULONG pin) { PPCFILTER_DESCRIPTOR d; ((IMiniport*)((FakePort*)u)->mini)->GetDescription(&d); CHECK(pin < d->PinCount && d->Pins[pin].KsPinDescriptor.Communication == KSPIN_COMMUNICATION_NONE); return d->Pins[pin].KsPinDescriptor.DataFlow; };
    CHECK(flow(a, pa) == KSPIN_DATAFLOW_OUT && flow(b, pb) == KSPIN_DATAFLOW_IN); ++g_links; return 0;
}
NTSTATUS PcRegisterAdapterPowerManagement(PUNKNOWN u, PVOID) { if (Deny()) return STATUS_UNSUCCESSFUL; return u->QueryInterface(IID_IAdapterPowerManagement, (PVOID*)&g_power); }
static NTSTATUS Start() { g_subs.clear(); g_links = 0; return g_start((PDEVICE_OBJECT)1, (PIRP)1, (PRESOURCELIST)1); }
static void Remove() { if (g_power) g_power->Release(); g_power = nullptr; for (auto& s : g_subs) s.second->Release(); g_subs.clear(); }

struct FakePortStream final : IPortWaveRTStream {
    std::atomic<LONG> refs{1}; ULONG shorten = 0; bool noMap = false;
    NTSTATUS NTAPI QueryInterface(REFIID, PVOID*) override { return STATUS_NOT_IMPLEMENTED; }
    ULONG NTAPI AddRef() override { return ++refs; } ULONG NTAPI Release() override { return --refs; }
    // Pagina de guarda antes e depois: qualquer acesso fora do buffer derruba o teste na hora.
    PMDL NTAPI AllocatePagesForMdl(PHYSICAL_ADDRESS, SIZE_T n) override {
        if (Deny()) return nullptr;
        const ULONG r = (ULONG)((n + 4095) & ~4095ull); BYTE* b = (BYTE*)VirtualAlloc(0, r + 8192, MEM_RESERVE, PAGE_NOACCESS);
        VirtualAlloc(b + 4096, r, MEM_COMMIT, PAGE_READWRITE); memset(b + 4096, 0xCD, r); ++g_pages; return new MDL{ r - shorten, b + 4096, false }; }
    PMDL NTAPI AllocateContiguousPagesForMdl(PHYSICAL_ADDRESS, SIZE_T) override { return nullptr; }
    PVOID NTAPI MapAllocatedPages(PMDL m, MEMORY_CACHING_TYPE c) override { CHECK(c == MmCached && !m->mapped); if (noMap || Deny()) return nullptr; m->mapped = true; ++g_maps; return m->mem; }
    VOID NTAPI UnmapAllocatedPages(PVOID p, PMDL m) override { CHECK(m->mapped && p == m->mem); m->mapped = false; --g_maps; DWORD o; VirtualProtect(m->mem, m->ByteCount, PAGE_NOACCESS, &o); }
    VOID NTAPI FreePagesFromMdl(PMDL m) override { CHECK(!m->mapped); VirtualFree(m->mem - 4096, 0, MEM_RELEASE); --g_pages; delete m; }
};

struct Fmt { KSDATAFORMAT k; WAVEFORMATEXTENSIBLE w; };
static Fmt MkFmt(int ch, bool flt)
{
    Fmt f = {}; f.k.FormatSize = sizeof f; f.k.MajorFormat = KSDATAFORMAT_TYPE_AUDIO; f.k.SubFormat = flt ? KSDATAFORMAT_SUBTYPE_IEEE_FLOAT : KSDATAFORMAT_SUBTYPE_PCM; f.k.Specifier = KSDATAFORMAT_SPECIFIER_WAVEFORMATEX;
    const int bits = flt ? 32 : 16; f.w.Format = { WAVE_FORMAT_EXTENSIBLE, (WORD)ch, 48000, (DWORD)(48000 * ch * bits / 8), (WORD)(ch * bits / 8), (WORD)bits, 22 }; f.w.Samples.wValidBitsPerSample = (WORD)bits; f.w.SubFormat = f.k.SubFormat; return f;
}
static IMiniportWaveRT* Wave(bool cap) { return (IMiniportWaveRT*)g_subs[cap ? L"WaveCapture" : L"WaveRender"]->mini; }

struct Client {
    FakePortStream port; IMiniportWaveRTStream* raw = nullptr; IMiniportWaveRTStreamNotification* s = nullptr; PMDL mdl = nullptr; ULONG bytes = 0; KEVENT ev = {}; bool cap;
    NTSTATUS Open(bool c, Fmt f, ULONG req = 0) {
        cap = c; NTSTATUS st = Wave(c)->NewStream(&raw, &port, c ? 1 : 0, c, &f.k); if (st < 0) { raw = nullptr; return st; }
        CHECK(raw->QueryInterface(IID_IMiniportWaveRTStreamNotification, (PVOID*)&s) == 0);
        if (!req) return 0; ULONG off = 9; MEMORY_CACHING_TYPE ct; st = s->AllocateBufferWithNotification(2, req, &mdl, &bytes, &off, &ct); if (st < 0) { mdl = nullptr; return st; }
        CHECK(off == 0 && ct == MmCached && bytes >= req); return s->RegisterNotificationEvent(&ev); }
    void Run() { CHECK(!s->SetState(KSSTATE_ACQUIRE) && !s->SetState(KSSTATE_PAUSE) && !s->SetState(KSSTATE_RUN)); }
    void Stop() { CHECK(!s->SetState(KSSTATE_PAUSE) && !s->SetState(KSSTATE_ACQUIRE) && !s->SetState(KSSTATE_STOP)); }
    ULONG Pos() { KSAUDIO_POSITION p; CHECK(!s->GetPosition(&p) && p.PlayOffset == p.WriteOffset); return (ULONG)p.PlayOffset; }
    void Close(bool polite = true) { if (s) { if (polite && mdl) { s->UnregisterNotificationEvent(&ev); s->FreeBufferWithNotification(mdl, bytes); } s->Release(); raw->Release(); } s = nullptr; raw = nullptr; mdl = nullptr; CHECK(port.refs == 1); }
};
static void Clean() { CHECK(g_pool == 0); CHECK(g_pages == 0); CHECK(g_maps == 0); CHECK(g_timers == 0); CHECK(g_ports == 0); }

static void Descriptors()
{
    CHECK(!Start()); CHECK(g_links == 2 && g_subs.size() == 4 && g_power);
    for (int c = 0; c < 2; ++c) {
        PPCFILTER_DESCRIPTOR d; Wave(c != 0)->GetDescription(&d); const ULONG pin = c ? 1 : 0; const KSPIN_DESCRIPTOR& p = d->Pins[pin].KsPinDescriptor;
        CHECK(p.Communication == KSPIN_COMMUNICATION_SINK && p.DataFlow == (c ? KSPIN_DATAFLOW_OUT : KSPIN_DATAFLOW_IN) && d->Pins[pin].MaxGlobalInstanceCount == 1 && p.DataRangesCount == 2);
        for (ULONG r = 0; r < p.DataRangesCount; ++r) {
            KSDATARANGE_AUDIO q = *(KSDATARANGE_AUDIO*)p.DataRanges[r]; q.MaximumChannels = 8; q.MinimumSampleFrequency = 8000; q.MaximumSampleFrequency = 192000; q.MinimumBitsPerSample = 8; q.MaximumBitsPerSample = 32;
            ULONG n = 0; Fmt o; auto isect = [&](ULONG cap, void* out) { return Wave(c != 0)->DataRangeIntersection(pin, &q.DataRange, p.DataRanges[r], cap, out, &n); };
            CHECK(isect(0, nullptr) == STATUS_BUFFER_OVERFLOW && n == sizeof(Fmt)); CHECK(isect(10, &o) == STATUS_BUFFER_TOO_SMALL); CHECK(isect(sizeof o, &o) == 0 && o.w.Format.nChannels == 2);
            Client k; CHECK(!k.Open(c != 0, o)); k.Close();                     // o formato oferecido tem de abrir
            q.MaximumChannels = 1; CHECK(isect(sizeof o, &o) == 0 && o.w.Format.nChannels == 1); CHECK(!k.Open(c != 0, o)); k.Close();
            q.MinimumSampleFrequency = 96000; CHECK(isect(sizeof o, &o) == STATUS_NO_MATCH);
            CHECK(Wave(c != 0)->DataRangeIntersection(1 - pin, &q.DataRange, p.DataRanges[r], 0, nullptr, &n) == STATUS_NO_MATCH);
        }
        Client k; Fmt b = MkFmt(2, false); b.w.Format.nSamplesPerSec = 44100; CHECK(k.Open(c != 0, b) == STATUS_NOT_SUPPORTED);
        b = MkFmt(2, false); b.k.FormatSize = 70; CHECK(k.Open(c != 0, b) == STATUS_NOT_SUPPORTED); b = MkFmt(2, false); b.k.SubFormat = KSDATAFORMAT_SUBTYPE_IEEE_FLOAT; CHECK(k.Open(c != 0, b) == STATUS_NOT_SUPPORTED);
        Client a, e; CHECK(!a.Open(c != 0, MkFmt(2, true), 7680)); CHECK(e.Open(c != 0, MkFmt(2, true)) == STATUS_DEVICE_BUSY);
        Fmt g = MkFmt(1, false); CHECK(a.s->SetFormat(&g.k) == STATUS_INVALID_DEVICE_STATE); CHECK(a.s->AllocateAudioBuffer(100, &e.mdl, &e.bytes, &e.bytes, (MEMORY_CACHING_TYPE*)&e.cap) == STATUS_DEVICE_BUSY);
        a.Close(); CHECK(!e.Open(c != 0, g)); CHECK(e.s->SetState(KSSTATE_RUN) == STATUS_INVALID_DEVICE_STATE); e.mdl = nullptr; e.Close();
    }
    Remove(); Clean();
}

static void Streaming()
{
    CHECK(!Start());
    Client r, c; CHECK(!r.Open(false, MkFmt(2, true), 7680)); CHECK(!c.Open(true, MkFmt(1, false), 1920));
    CHECK(r.bytes == 7680 && c.bytes == 1920);
    for (int cycle = 0; cycle < 50; ++cycle) {
        for (int i = 0; i < 1920; ++i) ((float*)r.mdl->mem)[i] = 0.25f;
        r.Run(); RunFor(12345); c.Run(); r.ev.sets = c.ev.sets = 0;
        long lastR = 0;
        for (int ms = 0; ms < 200; ++ms) { RunFor(10000); if (r.ev.sets != lastR) { lastR = r.ev.sets; const ULONG half = r.Pos() < 3840 ? 1 : 0; for (int i = 0; i < 960; ++i) ((float*)r.mdl->mem)[half * 960 + i] = 0.25f; } }
        CHECK(r.ev.sets == 20 && abs(c.ev.sets - 20) <= 1);
        bool good = true; for (int i = 0; i < 960; ++i) good &= ((short*)c.mdl->mem)[i] == 8192; CHECK(good);
        const ULONG p = r.Pos(); CHECK(!r.s->SetState(KSSTATE_PAUSE)); RunFor(500000); CHECK(r.Pos() == p);      // pausa segura a posicao
        good = true; for (int i = 0; i < 960; ++i) good &= ((short*)c.mdl->mem)[i] == 0; CHECK(good);          // render parado = silencio
        c.Stop(); CHECK(c.Pos() == 0); CHECK(!g_timer->due); r.Stop(); CHECK(r.Pos() == 0);
        const long f = g_timer->fired; RunFor(100000000); CHECK(g_timer->fired == f);                          // parado = zero despertares
    }
    // energia: dorme com os dois rodando e volta
    r.Run(); c.Run(); RunFor(50000); POWER_STATE ps; ps.DeviceState = PowerDeviceD3; g_power->PowerChangeState(ps); const ULONG p = c.Pos(); CHECK(!g_timer->due);
    RunFor(36000000000ll * 8); CHECK(c.Pos() == p); ps.DeviceState = PowerDeviceD0; g_power->PowerChangeState(ps); g_power->PowerChangeState(ps); CHECK(g_timer->due != 0);
    const long s0 = c.ev.sets; RunFor(1000000); CHECK(c.ev.sets - s0 == 10);
    // custo: despertares por segundo com os dois lados ativos
    const long f0 = g_timer->fired; RunFor(10000000 * 10); printf("  despertares/s com render e capture ativos: %.0f\n", (g_timer->fired - f0) / 10.0);
    c.Close(false); r.Close(false);         // fecha rodando e sem liberar: o destrutor tem de limpar
    Remove(); Clean();
}

static void Failures()
{
    int ok = 0;
    for (int n = 0; n < 40; ++n) {
        g_failAlloc = n; const NTSTATUS st = Start(); g_failAlloc = -1; if (st >= 0) ++ok; Remove(); Clean();
    }
    CHECK(ok > 0 && ok < 40);
    CHECK(!Start());
    for (int n = 0; n < 6; ++n) { Client a; g_failAlloc = n; const NTSTATUS st = a.Open(true, MkFmt(2, false), 3840); g_failAlloc = -1; CHECK(n >= 3 ? st == 0 : st == STATUS_INSUFFICIENT_RESOURCES); a.Close(); }
    { Client a; a.port.shorten = 4096; CHECK(a.Open(true, MkFmt(2, false), 3840) == STATUS_INSUFFICIENT_RESOURCES); a.Close(); }
    { Client a; CHECK(!a.Open(true, MkFmt(2, false))); MEMORY_CACHING_TYPE ct; ULONG o; CHECK(a.s->AllocateBufferWithNotification(3, 100, &a.mdl, &a.bytes, &o, &ct) == STATUS_INVALID_PARAMETER);
      CHECK(!a.s->AllocateAudioBuffer(0xFFFFFFFF, &a.mdl, &a.bytes, &o, &ct)); CHECK(a.bytes == 48000 * 4);     // pedido absurdo e limitado a 1 s
      KEVENT e[5]; for (int i = 0; i < 4; ++i) CHECK(!a.s->RegisterNotificationEvent(&e[i])); CHECK(a.s->RegisterNotificationEvent(&e[4]) < 0); CHECK(!a.s->UnregisterNotificationEvent(&e[2])); CHECK(a.s->UnregisterNotificationEvent(&e[2]) < 0);
      a.s->FreeAudioBuffer(a.mdl, a.bytes); a.mdl = nullptr; a.Close(); }
    Remove(); Clean();
}

// Threads de verdade abrindo, tocando e fechando ao mesmo tempo que o timer: uso apos liberar vira queda na hora.
static void Concurrency()
{
    g_real = true; CHECK(!Start());
    std::atomic<bool> stop{false}; std::atomic<long> cycles{0};
    auto work = [&](bool cap, unsigned seed) {
        std::mt19937 rng(seed);
        while (!stop) {
            Client k; if (k.Open(cap, MkFmt(1 + rng() % 2, rng() % 2 != 0), 576 + rng() % 8000) < 0) { CHECK(false); break; }
            for (int j = rng() % 4; j >= 0; --j) { k.Run(); const long long e = Now() + rng() % 30000; while (Now() < e) { k.Pos(); if (rng() % 3 == 0) k.mdl->mem[rng() % k.bytes] = (BYTE)rng(); } if (rng() % 3) k.Stop(); else k.s->SetState(KSSTATE_PAUSE); }
            if (rng() % 2) k.s->SetState(KSSTATE_RUN);
            k.Close(rng() % 4 != 0); ++cycles;
        }
    };
    std::thread a(work, false, 1), b(work, true, 2), p([&] { std::mt19937 rng(3); while (!stop) { POWER_STATE s; s.DeviceState = rng() % 4 ? PowerDeviceD0 : PowerDeviceD3; g_power->PowerChangeState(s); Sleep(1); } });
    Sleep(8000); stop = true; a.join(); b.join(); p.join();
    printf("  %ld ciclos abrir/tocar/fechar em 8 s com 3 threads + timer\n", cycles.load());
    Remove(); Clean(); g_real = false;
}

extern "C" NTSTATUS DriverEntry(PDRIVER_OBJECT, PUNICODE_STRING);
int main()
{
    CHECK(!DriverEntry(nullptr, nullptr)); CHECK(!g_add(nullptr, nullptr));
    printf("descritores e formatos\n"); Descriptors();
    printf("streaming\n"); Streaming();
    printf("falhas injetadas\n"); Failures();
    printf("concorrencia\n"); Concurrency();
    printf("%lld verificacoes, %d falhas\n", g_checks, g_fail);
    return g_fail != 0;
}
