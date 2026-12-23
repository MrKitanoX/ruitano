#include "nitido.h"

void* __cdecl operator new(size_t size, NonPaged) noexcept { return ExAllocatePool2(POOL_FLAG_NON_PAGED, size, NITIDO_TAG); }
void __cdecl operator delete(void* p, NonPaged) noexcept { if (p) ExFreePoolWithTag(p, NITIDO_TAG); }
void __cdecl operator delete(void* p) noexcept { if (p) ExFreePoolWithTag(p, NITIDO_TAG); }
void __cdecl operator delete(void* p, size_t) noexcept { if (p) ExFreePoolWithTag(p, NITIDO_TAG); }

CCable::CCable() : m_refs(1), m_timer(nullptr), m_freq(0), m_suspended(false)
{
    KeInitializeSpinLock(&m_lock);
    RtlZeroMemory(&m_core, sizeof(m_core));
    RtlZeroMemory(m_events, sizeof(m_events));
    // Formato inofensivo ate o primeiro Attach: FrameBytes() nunca vale zero.
    m_core.render.fmt = { 2, nitido::Sample::S16 };
    m_core.capture.fmt = { 2, nitido::Sample::S16 };
    LARGE_INTEGER freq;
    KeQueryPerformanceCounter(&freq);
    m_freq = static_cast<ULONGLONG>(freq.QuadPart);
    m_core.last = Now();
}

// Ultima referencia: sem streams, logo sem rearme. Espera um callback que ainda esteja em curso.
CCable::~CCable()
{
    if (m_timer) ExDeleteTimer(m_timer, TRUE, TRUE, nullptr);
}

NTSTATUS CCable::Create(CCable** out)
{
    *out = nullptr;
    CCable* c = new (NonPaged{}) CCable();
    if (!c) return STATUS_INSUFFICIENT_RESOURCES;
    c->m_timer = ExAllocateTimer(OnTimer, c, EX_TIMER_HIGH_RESOLUTION);
    if (!c->m_timer) {
        c->Release();
        return STATUS_INSUFFICIENT_RESOURCES;
    }
    *out = c;
    return STATUS_SUCCESS;
}

NTSTATUS NTAPI CCable::QueryInterface(REFIID iid, PVOID* object)
{
    if (!object) return STATUS_INVALID_PARAMETER;
    if (IsEqualGUID(iid, IID_IUnknown) || IsEqualGUID(iid, IID_IAdapterPowerManagement)) {
        *object = static_cast<IAdapterPowerManagement*>(this);
        AddRef();
        return STATUS_SUCCESS;
    }
    *object = nullptr;
    return STATUS_INVALID_PARAMETER;
}

ULONG NTAPI CCable::AddRef() { return static_cast<ULONG>(InterlockedIncrement(&m_refs)); }

// Sempre em PASSIVE_LEVEL: quem segura referencia sao miniports, streams e o PortCls.
ULONG NTAPI CCable::Release()
{
    const LONG n = InterlockedDecrement(&m_refs);
    if (n == 0) delete this;
    return static_cast<ULONG>(n);
}

ULONGLONG CCable::Now() const
{
    return nitido::TicksToFrames(static_cast<ULONGLONG>(KeQueryPerformanceCounter(nullptr).QuadPart), m_freq);
}

// ---------------------------------------------------------------- energia

void NTAPI CCable::PowerChangeState(POWER_STATE state)
{
    KIRQL irql;
    KeAcquireSpinLock(&m_lock, &irql);
    if (state.DeviceState == PowerDeviceD0) {
        if (m_suspended) {
            m_suspended = false;
            m_core.last = Now();                // o tempo dormindo nao existe para os streams
            ArmLocked();
        }
    } else if (!m_suspended) {
        PumpLocked();
        m_suspended = true;
        ExCancelTimer(m_timer, nullptr);
    }
    KeReleaseSpinLock(&m_lock, irql);
}

NTSTATUS NTAPI CCable::QueryPowerChangeState(POWER_STATE) { return STATUS_SUCCESS; }
NTSTATUS NTAPI CCable::QueryDeviceCapabilities(PDEVICE_CAPABILITIES) { return STATUS_SUCCESS; }

// ---------------------------------------------------------------- relogio e timer

void CCable::SignalLocked(Direction d)
{
    for (ULONG i = 0; i < kMaxEvents; ++i)
        if (m_events[d][i]) KeSetEvent(m_events[d][i], 0, FALSE);
}

void CCable::PumpLocked()
{
    if (m_suspended) return;
    const ULONG who = nitido::Advance(m_core, Now());
    if (who & nitido::kNotifyRender) SignalLocked(DirRender);
    if (who & nitido::kNotifyCapture) SignalLocked(DirCapture);
}

// Disparo unico, rearmado a cada vez: com os streams parados o driver nao acorda a CPU.
void CCable::ArmLocked()
{
    if (m_suspended || !nitido::AnyRunning(m_core)) return;
    ExSetTimer(m_timer, -nitido::FramesToHundredNs(nitido::NextWait(m_core)), 0, nullptr);
}

_Use_decl_annotations_
VOID CCable::OnTimer(PEX_TIMER, PVOID context)
{
    CCable* self = static_cast<CCable*>(context);
    if (!self) return;
    KIRQL irql;
    KeAcquireSpinLock(&self->m_lock, &irql);
    self->PumpLocked();
    self->ArmLocked();
    KeReleaseSpinLock(&self->m_lock, irql);
}

// ---------------------------------------------------------------- streams

NTSTATUS CCable::Attach(Direction d, const nitido::Format& f)
{
    KIRQL irql;
    NTSTATUS st = STATUS_DEVICE_BUSY;
    KeAcquireSpinLock(&m_lock, &irql);
    nitido::Stream& s = Side(d);
    if (!s.attached) {
        s = { nullptr, 0, 0, f, 0, true, false };
        st = STATUS_SUCCESS;
    }
    KeReleaseSpinLock(&m_lock, irql);
    return st;
}

void CCable::Detach(Direction d)
{
    KIRQL irql;
    KeAcquireSpinLock(&m_lock, &irql);
    PumpLocked();
    nitido::Stream& s = Side(d);
    s = { nullptr, 0, 0, s.fmt, 0, false, false };
    for (ULONG i = 0; i < kMaxEvents; ++i) m_events[d][i] = nullptr;
    if (!nitido::AnyRunning(m_core)) ExCancelTimer(m_timer, nullptr);
    KeReleaseSpinLock(&m_lock, irql);
}

NTSTATUS CCable::SetFormat(Direction d, const nitido::Format& f)
{
    KIRQL irql;
    KeAcquireSpinLock(&m_lock, &irql);
    nitido::Stream& s = Side(d);
    // Com buffer alocado o tamanho do quadro nao pode mudar: "frames" foi calculado com o antigo.
    const bool same = s.fmt.channels == f.channels && s.fmt.sample == f.sample;
    const NTSTATUS st = same || (!s.buf && !s.running) ? STATUS_SUCCESS : STATUS_INVALID_DEVICE_STATE;
    if (NT_SUCCESS(st)) s.fmt = f;
    KeReleaseSpinLock(&m_lock, irql);
    return st;
}

void CCable::SetBuffer(Direction d, void* va, ULONG frames, ULONG period)
{
    KIRQL irql;
    KeAcquireSpinLock(&m_lock, &irql);
    PumpLocked();
    nitido::Stream& s = Side(d);
    s.buf = static_cast<nitido::u8*>(va);
    s.frames = frames;
    s.period = period;
    s.pos = 0;
    KeReleaseSpinLock(&m_lock, irql);
}

void CCable::ClearBuffer(Direction d)
{
    KIRQL irql;
    KeAcquireSpinLock(&m_lock, &irql);
    PumpLocked();
    nitido::Stream& s = Side(d);
    s.buf = nullptr;
    s.frames = 0;
    s.period = 0;
    s.pos = 0;
    s.running = false;
    if (!nitido::AnyRunning(m_core)) ExCancelTimer(m_timer, nullptr);
    KeReleaseSpinLock(&m_lock, irql);
}

NTSTATUS CCable::SetState(Direction d, KSSTATE state)
{
    NTSTATUS st = STATUS_SUCCESS;
    KIRQL irql;
    KeAcquireSpinLock(&m_lock, &irql);
    PumpLocked();                               // fecha o intervalo no estado antigo
    nitido::Stream& s = Side(d);
    switch (state) {
    case KSSTATE_RUN:
        if (s.buf) s.running = true;
        else st = STATUS_INVALID_DEVICE_STATE;
        break;
    case KSSTATE_PAUSE:
    case KSSTATE_ACQUIRE:
        s.running = false;                      // posicao mantida
        break;
    case KSSTATE_STOP:
        s.running = false;
        s.pos = 0;
        // O proximo a gravar nao pode ouvir o fim da conversa anterior.
        if (d == DirCapture && s.buf) RtlZeroMemory(s.buf, static_cast<SIZE_T>(s.frames) * s.fmt.FrameBytes());
        break;
    default:
        st = STATUS_INVALID_PARAMETER;
        break;
    }
    if (nitido::AnyRunning(m_core)) ArmLocked();
    else ExCancelTimer(m_timer, nullptr);
    KeReleaseSpinLock(&m_lock, irql);
    return st;
}

// Processa ate agora antes de responder: a posicao informada nunca passa do que ja foi copiado.
ULONG CCable::Position(Direction d)
{
    KIRQL irql;
    KeAcquireSpinLock(&m_lock, &irql);
    PumpLocked();
    const ULONG p = nitido::PositionBytes(Side(d));
    KeReleaseSpinLock(&m_lock, irql);
    return p;
}

// O PortCls garante o evento valido ate UnregisterNotificationEvent. Como o disparo tambem ocorre com a
// trava, depois de RemoveEvent ninguem mais usa o ponteiro.
NTSTATUS CCable::AddEvent(Direction d, PKEVENT ev)
{
    if (!ev) return STATUS_INVALID_PARAMETER;
    NTSTATUS st = STATUS_INSUFFICIENT_RESOURCES;
    KIRQL irql;
    KeAcquireSpinLock(&m_lock, &irql);
    for (ULONG i = 0; i < kMaxEvents; ++i)
        if (!m_events[d][i]) {
            m_events[d][i] = ev;
            st = STATUS_SUCCESS;
            break;
        }
    KeReleaseSpinLock(&m_lock, irql);
    return st;
}

NTSTATUS CCable::RemoveEvent(Direction d, PKEVENT ev)
{
    if (!ev) return STATUS_INVALID_PARAMETER;
    NTSTATUS st = STATUS_NOT_FOUND;
    KIRQL irql;
    KeAcquireSpinLock(&m_lock, &irql);
    for (ULONG i = 0; i < kMaxEvents; ++i)
        if (m_events[d][i] == ev) {
            m_events[d][i] = nullptr;
            st = STATUS_SUCCESS;
            break;
        }
    KeReleaseSpinLock(&m_lock, irql);
    return st;
}
