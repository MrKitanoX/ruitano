// Miniports de topologia: so ligam o filtro de onda ao "conector" que o Windows mostra como dispositivo.
// Sem nos de volume ou mudo: o Windows faz os dois por software.
#include "nitido.h"

// Nomes exibidos; os textos ficam no INF, em HKR\MediaCategories.
static const GUID g_nameEntrada = { 0x2c7de0a4, 0x5b0e, 0x4d43, { 0x9a, 0x61, 0x0f, 0x3e, 0x8b, 0x52, 0xc7, 0x1d } };
static const GUID g_nameMicrofone = { 0x7f1b9c36, 0xe2d8, 0x4a75, { 0xb4, 0x0c, 0x63, 0x9d, 0x15, 0xa8, 0xf0, 0x2e } };

static KSDATARANGE g_range = {
    sizeof(KSDATARANGE), 0, 0, 0, STATICGUIDOF(KSDATAFORMAT_TYPE_AUDIO), STATICGUIDOF(KSDATAFORMAT_SUBTYPE_ANALOG), STATICGUIDOF(KSDATAFORMAT_SPECIFIER_NONE)
};
static const PKSDATARANGE g_ranges[] = { &g_range };

#define PIN(flow, category, name) \
    { 0, 0, 0, nullptr, { 0, nullptr, 0, nullptr, ARRAYSIZE(g_ranges), g_ranges, flow, KSPIN_COMMUNICATION_NONE, category, name, { 0 } } }

static const PCPIN_DESCRIPTOR g_renderPins[] = {
    PIN(KSPIN_DATAFLOW_IN, &KSCATEGORY_AUDIO, nullptr),
    PIN(KSPIN_DATAFLOW_OUT, &KSNODETYPE_LINE_CONNECTOR, &g_nameEntrada),    // nao "alto-falante": nao ha som ali
};
static const PCPIN_DESCRIPTOR g_capturePins[] = {
    PIN(KSPIN_DATAFLOW_IN, &KSNODETYPE_MICROPHONE, &g_nameMicrofone),
    PIN(KSPIN_DATAFLOW_OUT, &KSCATEGORY_AUDIO, nullptr),
};
static const PCCONNECTION_DESCRIPTOR g_links[] = { { PCFILTER_NODE, TopoPinIn, PCFILTER_NODE, TopoPinOut } };
static const GUID g_categories[] = { STATICGUIDOF(KSCATEGORY_AUDIO), STATICGUIDOF(KSCATEGORY_TOPOLOGY) };

static PCFILTER_DESCRIPTOR g_filters[2] = {
    { 0, nullptr, sizeof(PCPIN_DESCRIPTOR), ARRAYSIZE(g_renderPins), g_renderPins, sizeof(PCNODE_DESCRIPTOR), 0, nullptr, ARRAYSIZE(g_links), g_links, ARRAYSIZE(g_categories), g_categories },
    { 0, nullptr, sizeof(PCPIN_DESCRIPTOR), ARRAYSIZE(g_capturePins), g_capturePins, sizeof(PCNODE_DESCRIPTOR), 0, nullptr, ARRAYSIZE(g_links), g_links, ARRAYSIZE(g_categories), g_categories },
};

class CTopology final : public IMiniportTopology
{
public:
    explicit CTopology(Direction d) : m_refs(1), m_dir(d) {}

    NTSTATUS NTAPI QueryInterface(REFIID iid, PVOID* object) override
    {
        if (!object) return STATUS_INVALID_PARAMETER;
        if (IsEqualGUID(iid, IID_IUnknown) || IsEqualGUID(iid, IID_IMiniport) || IsEqualGUID(iid, IID_IMiniportTopology)) {
            *object = static_cast<IMiniportTopology*>(this);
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
        *description = &g_filters[m_dir];
        return STATUS_SUCCESS;
    }
    NTSTATUS NTAPI DataRangeIntersection(ULONG, PKSDATARANGE, PKSDATARANGE, ULONG, PVOID, PULONG) override { return STATUS_NOT_IMPLEMENTED; }
    NTSTATUS NTAPI Init(PUNKNOWN, PRESOURCELIST, PPORTTOPOLOGY) override { return STATUS_SUCCESS; }

private:
    ~CTopology() {}
    LONG m_refs;
    Direction m_dir;
};

NTSTATUS CreateTopologyMiniport(Direction d, PUNKNOWN* out)
{
    CTopology* t = new (NonPaged{}) CTopology(d);
    *out = t;
    return t ? STATUS_SUCCESS : STATUS_INSUFFICIENT_RESOURCES;
}
