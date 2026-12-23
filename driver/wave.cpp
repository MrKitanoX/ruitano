// Miniports WaveRT (render e capture) e seus streams.
#include "nitido.h"

using nitido::Format;
using nitido::Sample;

// ---------------------------------------------------------------- descritores

static KSDATARANGE_AUDIO g_rangeS16 = {
    { sizeof(KSDATARANGE_AUDIO), 0, 0, 0, STATICGUIDOF(KSDATAFORMAT_TYPE_AUDIO), STATICGUIDOF(KSDATAFORMAT_SUBTYPE_PCM), STATICGUIDOF(KSDATAFORMAT_SPECIFIER_WAVEFORMATEX) },
    2, 16, 16, nitido::kRate, nitido::kRate
};
static KSDATARANGE_AUDIO g_rangeF32 = {
    { sizeof(KSDATARANGE_AUDIO), 0, 0, 0, STATICGUIDOF(KSDATAFORMAT_TYPE_AUDIO), STATICGUIDOF(KSDATAFORMAT_SUBTYPE_IEEE_FLOAT), STATICGUIDOF(KSDATAFORMAT_SPECIFIER_WAVEFORMATEX) },
    2, 32, 32, nitido::kRate, nitido::kRate
};
static const PKSDATARANGE g_streamRanges[] = { reinterpret_cast<PKSDATARANGE>(&g_rangeS16), reinterpret_cast<PKSDATARANGE>(&g_rangeF32) };

static KSDATARANGE g_rangeBridge = {
    sizeof(KSDATARANGE), 0, 0, 0, STATICGUIDOF(KSDATAFORMAT_TYPE_AUDIO), STATICGUIDOF(KSDATAFORMAT_SUBTYPE_ANALOG), STATICGUIDOF(KSDATAFORMAT_SPECIFIER_NONE)
};
static const PKSDATARANGE g_bridgeRanges[] = { &g_rangeBridge };

#define PIN_STREAM(flow, name) \
    { 1, 1, 0, nullptr, { 0, nullptr, 0, nullptr, ARRAYSIZE(g_streamRanges), g_streamRanges, flow, KSPIN_COMMUNICATION_SINK, &KSCATEGORY_AUDIO, name, { 0 } } }
#define PIN_BRIDGE(flow) \
    { 0, 0, 0, nullptr, { 0, nullptr, 0, nullptr, ARRAYSIZE(g_bridgeRanges), g_bridgeRanges, flow, KSPIN_COMMUNICATION_NONE, &KSCATEGORY_AUDIO, nullptr, { 0 } } }

static const PCPIN_DESCRIPTOR g_renderPins[] = { PIN_STREAM(KSPIN_DATAFLOW_IN, nullptr), PIN_BRIDGE(KSPIN_DATAFLOW_OUT) };
static const PCPIN_DESCRIPTOR g_capturePins[] = { PIN_BRIDGE(KSPIN_DATAFLOW_IN), PIN_STREAM(KSPIN_DATAFLOW_OUT, &KSAUDFNAME_RECORDING_CONTROL) };
static const PCCONNECTION_DESCRIPTOR g_renderLinks[] = { { PCFILTER_NODE, WaveRenderPinStream, PCFILTER_NODE, WaveRenderPinBridge } };
static const PCCONNECTION_DESCRIPTOR g_captureLinks[] = { { PCFILTER_NODE, WaveCapturePinBridge, PCFILTER_NODE, WaveCapturePinStream } };
static const GUID g_renderCategories[] = { STATICGUIDOF(KSCATEGORY_AUDIO), STATICGUIDOF(KSCATEGORY_RENDER), STATICGUIDOF(KSCATEGORY_REALTIME) };
static const GUID g_captureCategories[] = { STATICGUIDOF(KSCATEGORY_AUDIO), STATICGUIDOF(KSCATEGORY_CAPTURE), STATICGUIDOF(KSCATEGORY_REALTIME) };

static PCFILTER_DESCRIPTOR g_waveFilters[2] = {
    { 0, nullptr, sizeof(PCPIN_DESCRIPTOR), ARRAYSIZE(g_renderPins), g_renderPins, sizeof(PCNODE_DESCRIPTOR), 0, nullptr,
      ARRAYSIZE(g_renderLinks), g_renderLinks, ARRAYSIZE(g_renderCategories), g_renderCategories },
    { 0, nullptr, sizeof(PCPIN_DESCRIPTOR), ARRAYSIZE(g_capturePins), g_capturePins, sizeof(PCNODE_DESCRIPTOR), 0, nullptr,
      ARRAYSIZE(g_captureLinks), g_captureLinks, ARRAYSIZE(g_captureCategories), g_captureCategories },
};

// ---------------------------------------------------------------- formatos

static bool ParseKsFormat(const KSDATAFORMAT* df, Format* out)
{
    if (!df || df->FormatSize < sizeof(KSDATAFORMAT) + sizeof(WAVEFORMATEX)) return false;
    if (!IsEqualGUID(df->MajorFormat, KSDATAFORMAT_TYPE_AUDIO) || !IsEqualGUID(df->Specifier, KSDATAFORMAT_SPECIFIER_WAVEFORMATEX)) return false;
    Format f;
    if (!nitido::ParseWaveFormat(df + 1, df->FormatSize - sizeof(KSDATAFORMAT), &f)) return false;
    const bool sub = f.sample == Sample::S16 ? IsEqualGUID(df->SubFormat, KSDATAFORMAT_SUBTYPE_PCM) : IsEqualGUID(df->SubFormat, KSDATAFORMAT_SUBTYPE_IEEE_FLOAT);
    if (!sub) return false;
    *out = f;
    return true;
}

// ---------------------------------------------------------------- stream

class CStream final : public IMiniportWaveRTStreamNotification
{
public:
    // So depois de Attach ter dado certo: o destrutor faz o Detach.
    CStream(CCable* cable, Direction d, PPORTWAVERTSTREAM port, const Format& f)
        : m_refs(1), m_cable(cable), m_dir(d), m_port(port), m_fmt(f), m_mdl(nullptr), m_va(nullptr)
    {
        m_cable->AddRef();
        m_port->AddRef();
    }

    NTSTATUS NTAPI QueryInterface(REFIID iid, PVOID* object) override
    {
        if (!object) return STATUS_INVALID_PARAMETER;
        if (IsEqualGUID(iid, IID_IUnknown) || IsEqualGUID(iid, IID_IMiniportWaveRTStream) || IsEqualGUID(iid, IID_IMiniportWaveRTStreamNotification)) {
            *object = static_cast<IMiniportWaveRTStreamNotification*>(this);
            AddRef();
            return STATUS_SUCCESS;
        }
        *object = nullptr;
        return STATUS_INVALID_PARAMETER;
    }
    ULONG NTAPI AddRef() override { return static_cast<ULONG>(InterlockedIncrement(&m_refs)); }
    ULONG NTAPI Release() override
    {
        const LONG n = InterlockedDecrement(&m_refs);
        if (n == 0) delete this;
        return static_cast<ULONG>(n);
    }

    NTSTATUS NTAPI SetFormat(PKSDATAFORMAT format) override
    {
        Format f;
        if (!ParseKsFormat(format, &f)) return STATUS_NOT_SUPPORTED;
        const NTSTATUS st = m_cable->SetFormat(m_dir, f);
        if (NT_SUCCESS(st)) m_fmt = f;
        return st;
    }
    NTSTATUS NTAPI SetState(KSSTATE state) override { return m_cable->SetState(m_dir, state); }

    NTSTATUS NTAPI GetPosition(PKSAUDIO_POSITION position) override
    {
        if (!position) return STATUS_INVALID_PARAMETER;
        // Sem FIFO nem hardware: o que foi lido/gravado e o que toca/entra sao o mesmo ponto.
        position->PlayOffset = position->WriteOffset = m_cable->Position(m_dir);
        return STATUS_SUCCESS;
    }

    NTSTATUS NTAPI AllocateAudioBuffer(ULONG size, PMDL* mdl, PULONG actual, PULONG offset, MEMORY_CACHING_TYPE* cache) override
    {
        return Allocate(0, size, mdl, actual, offset, cache);
    }
    NTSTATUS NTAPI AllocateBufferWithNotification(ULONG count, ULONG size, PMDL* mdl, PULONG actual, PULONG offset, MEMORY_CACHING_TYPE* cache) override
    {
        if (count != 1 && count != 2) return STATUS_INVALID_PARAMETER;
        return Allocate(count, size, mdl, actual, offset, cache);
    }
    VOID NTAPI FreeAudioBuffer(PMDL mdl, ULONG) override { if (mdl == m_mdl) FreeBuffer(); }
    VOID NTAPI FreeBufferWithNotification(PMDL mdl, ULONG) override { if (mdl == m_mdl) FreeBuffer(); }

    VOID NTAPI GetHWLatency(PKSRTAUDIO_HWLATENCY latency) override
    {
        if (!latency) return;
        latency->FifoSize = 0;
        latency->ChipsetDelay = 0;
        latency->CodecDelay = 0;
    }
    // Sem registradores mapeaveis: o Windows passa a consultar GetPosition.
    NTSTATUS NTAPI GetPositionRegister(PKSRTAUDIO_HWREGISTER) override { return STATUS_UNSUCCESSFUL; }
    NTSTATUS NTAPI GetClockRegister(PKSRTAUDIO_HWREGISTER) override { return STATUS_UNSUCCESSFUL; }

    NTSTATUS NTAPI RegisterNotificationEvent(PKEVENT ev) override { return m_cable->AddEvent(m_dir, ev); }
    NTSTATUS NTAPI UnregisterNotificationEvent(PKEVENT ev) override { return m_cable->RemoveEvent(m_dir, ev); }

private:
    ~CStream()
    {
        FreeBuffer();
        m_cable->Detach(m_dir);
        m_port->Release();
        m_cable->Release();
    }

    NTSTATUS Allocate(ULONG count, ULONG size, PMDL* mdl, PULONG actual, PULONG offset, MEMORY_CACHING_TYPE* cache)
    {
        if (!mdl || !actual || !offset || !cache || size == 0) return STATUS_INVALID_PARAMETER;
        if (m_mdl) return STATUS_DEVICE_BUSY;
        const ULONG frames = nitido::PickBufferFrames(size, m_fmt, count);
        const ULONG bytes = frames * m_fmt.FrameBytes();
        PHYSICAL_ADDRESS high;
        high.QuadPart = MAXLONGLONG;
        PMDL pages = m_port->AllocatePagesForMdl(high, bytes);
        if (!pages) return STATUS_INSUFFICIENT_RESOURCES;
        const ULONG got = MmGetMdlByteCount(pages);     // pode vir menos do que o pedido
        PVOID va = got >= bytes ? m_port->MapAllocatedPages(pages, MmCached) : nullptr;
        if (!va) {
            m_port->FreePagesFromMdl(pages);
            return STATUS_INSUFFICIENT_RESOURCES;
        }
        RtlZeroMemory(va, got);                         // as paginas inteiras vao para o modo usuario
        m_mdl = pages;
        m_va = va;
        m_cable->SetBuffer(m_dir, va, frames, count ? frames / count : 0);
        *mdl = pages;
        *actual = bytes;
        *offset = 0;
        *cache = MmCached;
        return STATUS_SUCCESS;
    }

    void FreeBuffer()
    {
        if (!m_mdl) return;
        m_cable->ClearBuffer(m_dir);                    // antes de desmapear: o timer pode estar rodando
        m_port->UnmapAllocatedPages(m_va, m_mdl);
        m_port->FreePagesFromMdl(m_mdl);
        m_mdl = nullptr;
        m_va = nullptr;
    }

    LONG m_refs;
    CCable* m_cable;
    Direction m_dir;
    PPORTWAVERTSTREAM m_port;
    Format m_fmt;
    PMDL m_mdl;
    PVOID m_va;
};

// ---------------------------------------------------------------- miniport

class CWave final : public IMiniportWaveRT
{
public:
    CWave(CCable* cable, Direction d) : m_refs(1), m_cable(cable), m_dir(d) { m_cable->AddRef(); }

    NTSTATUS NTAPI QueryInterface(REFIID iid, PVOID* object) override
    {
        if (!object) return STATUS_INVALID_PARAMETER;
        if (IsEqualGUID(iid, IID_IUnknown) || IsEqualGUID(iid, IID_IMiniport) || IsEqualGUID(iid, IID_IMiniportWaveRT)) {
            *object = static_cast<IMiniportWaveRT*>(this);
            AddRef();
            return STATUS_SUCCESS;
        }
        *object = nullptr;
        return STATUS_INVALID_PARAMETER;
    }
    ULONG NTAPI AddRef() override { return static_cast<ULONG>(InterlockedIncrement(&m_refs)); }
    ULONG NTAPI Release() override
    {
        const LONG n = InterlockedDecrement(&m_refs);
        if (n == 0) delete this;
        return static_cast<ULONG>(n);
    }

    NTSTATUS NTAPI GetDescription(PPCFILTER_DESCRIPTOR* description) override
    {
        if (!description) return STATUS_INVALID_PARAMETER;
        *description = &g_waveFilters[m_dir];
        return STATUS_SUCCESS;
    }

    NTSTATUS NTAPI DataRangeIntersection(ULONG pin, PKSDATARANGE client, PKSDATARANGE mine, ULONG capacity, PVOID result, PULONG length) override
    {
        if (!client || !mine || !length) return STATUS_INVALID_PARAMETER;
        *length = 0;
        if (pin != StreamPin()) return STATUS_NO_MATCH;     // pinos de ponte nao tem formato
        if (client->FormatSize < sizeof(KSDATARANGE) || mine->FormatSize < sizeof(KSDATARANGE_AUDIO)) return STATUS_NO_MATCH;
        const KSDATARANGE_AUDIO* m = reinterpret_cast<const KSDATARANGE_AUDIO*>(mine);
        if (!Matches(client->MajorFormat, mine->MajorFormat, KSDATAFORMAT_TYPE_WILDCARD) ||
            !Matches(client->SubFormat, mine->SubFormat, KSDATAFORMAT_SUBTYPE_WILDCARD) ||
            !Matches(client->Specifier, mine->Specifier, KSDATAFORMAT_SPECIFIER_WILDCARD)) return STATUS_NO_MATCH;
        ULONG channels = m->MaximumChannels;
        const ULONG bits = m->MaximumBitsPerSample;
        if (client->FormatSize >= sizeof(KSDATARANGE_AUDIO) && IsEqualGUID(client->MajorFormat, KSDATAFORMAT_TYPE_AUDIO)) {
            const KSDATARANGE_AUDIO* c = reinterpret_cast<const KSDATARANGE_AUDIO*>(client);
            if (c->MaximumChannels == 0 || c->MinimumBitsPerSample > bits || c->MaximumBitsPerSample < bits ||
                c->MinimumSampleFrequency > nitido::kRate || c->MaximumSampleFrequency < nitido::kRate) return STATUS_NO_MATCH;
            if (c->MaximumChannels < channels) channels = c->MaximumChannels;
        }
        const ULONG need = sizeof(KSDATAFORMAT) + sizeof(WAVEFORMATEXTENSIBLE);
        *length = need;
        if (capacity == 0) return STATUS_BUFFER_OVERFLOW;
        if (capacity < need) return STATUS_BUFFER_TOO_SMALL;
        if (!result) return STATUS_INVALID_PARAMETER;

        KSDATAFORMAT* df = static_cast<KSDATAFORMAT*>(result);
        WAVEFORMATEXTENSIBLE* w = reinterpret_cast<WAVEFORMATEXTENSIBLE*>(df + 1);
        RtlZeroMemory(result, need);
        df->FormatSize = need;
        df->SampleSize = channels * bits / 8;
        df->MajorFormat = KSDATAFORMAT_TYPE_AUDIO;
        df->SubFormat = mine->SubFormat;
        df->Specifier = KSDATAFORMAT_SPECIFIER_WAVEFORMATEX;
        w->Format.wFormatTag = WAVE_FORMAT_EXTENSIBLE;
        w->Format.nChannels = static_cast<WORD>(channels);
        w->Format.nSamplesPerSec = nitido::kRate;
        w->Format.nBlockAlign = static_cast<WORD>(df->SampleSize);
        w->Format.nAvgBytesPerSec = nitido::kRate * df->SampleSize;
        w->Format.wBitsPerSample = static_cast<WORD>(bits);
        w->Format.cbSize = sizeof(WAVEFORMATEXTENSIBLE) - sizeof(WAVEFORMATEX);
        w->Samples.wValidBitsPerSample = static_cast<WORD>(bits);
        w->dwChannelMask = channels == 1 ? KSAUDIO_SPEAKER_MONO : KSAUDIO_SPEAKER_STEREO;
        w->SubFormat = mine->SubFormat;
        return STATUS_SUCCESS;
    }

    NTSTATUS NTAPI Init(PUNKNOWN, PRESOURCELIST, PPORTWAVERT) override { return STATUS_SUCCESS; }

    NTSTATUS NTAPI NewStream(PMINIPORTWAVERTSTREAM* out, PPORTWAVERTSTREAM port, ULONG pin, BOOLEAN capture, PKSDATAFORMAT format) override
    {
        if (!out || !port) return STATUS_INVALID_PARAMETER;
        *out = nullptr;
        if (pin != StreamPin() || (capture != FALSE) != (m_dir == DirCapture)) return STATUS_INVALID_PARAMETER;
        Format f;
        if (!ParseKsFormat(format, &f)) return STATUS_NOT_SUPPORTED;
        NTSTATUS st = m_cable->Attach(m_dir, f);
        if (!NT_SUCCESS(st)) return st;
        CStream* s = new (NonPaged{}) CStream(m_cable, m_dir, port, f);
        if (!s) {
            m_cable->Detach(m_dir);
            return STATUS_INSUFFICIENT_RESOURCES;
        }
        *out = s;                                           // a referencia inicial vai para o port
        return STATUS_SUCCESS;
    }

    NTSTATUS NTAPI GetDeviceDescription(PDEVICE_DESCRIPTION d) override
    {
        if (!d) return STATUS_INVALID_PARAMETER;
        RtlZeroMemory(d, sizeof(*d));
        d->Version = DEVICE_DESCRIPTION_VERSION1;
        d->Master = TRUE;
        d->ScatterGather = TRUE;
        d->Dma32BitAddresses = TRUE;
        d->Dma64BitAddresses = TRUE;
        d->InterfaceType = PNPBus;
        d->MaximumLength = MAXULONG;
        return STATUS_SUCCESS;
    }

private:
    ~CWave() { m_cable->Release(); }
    ULONG StreamPin() const { return m_dir == DirRender ? static_cast<ULONG>(WaveRenderPinStream) : static_cast<ULONG>(WaveCapturePinStream); }
    static bool Matches(const GUID& a, const GUID& b, const GUID& any) { return IsEqualGUID(a, b) || IsEqualGUID(a, any); }

    LONG m_refs;
    CCable* m_cable;
    Direction m_dir;
};

NTSTATUS CreateWaveMiniport(CCable* cable, Direction d, PUNKNOWN* out)
{
    CWave* w = new (NonPaged{}) CWave(cable, d);
    *out = w;
    return w ? STATUS_SUCCESS : STATUS_INSUFFICIENT_RESOURCES;
}
