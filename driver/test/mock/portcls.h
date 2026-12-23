// IMITACAO do portcls.h; ver ntddk.h ao lado.
#pragma once
typedef struct {
    ULONG InterfacesCount; const KSPIN_INTERFACE* Interfaces; ULONG MediumsCount; const KSPIN_MEDIUM* Mediums;
    ULONG DataRangesCount; const PKSDATARANGE* DataRanges; KSPIN_DATAFLOW DataFlow; KSPIN_COMMUNICATION Communication;
    const GUID* Category; const GUID* Name; union { LONGLONG Reserved; struct { ULONG ConstrainedDataRangesCount; PKSDATARANGE* ConstrainedDataRanges; }; };
} KSPIN_DESCRIPTOR;
struct PCAUTOMATION_TABLE;
typedef struct { ULONG MaxGlobalInstanceCount, MaxFilterInstanceCount, MinFilterInstanceCount; const PCAUTOMATION_TABLE* AutomationTable; KSPIN_DESCRIPTOR KsPinDescriptor; } PCPIN_DESCRIPTOR;
typedef struct { ULONG Flags; const PCAUTOMATION_TABLE* AutomationTable; const GUID* Type; const GUID* Name; } PCNODE_DESCRIPTOR;
typedef struct { ULONG FromNode, FromNodePin, ToNode, ToNodePin; } PCCONNECTION_DESCRIPTOR;
#define PCFILTER_NODE ((ULONG)-1)
typedef struct { ULONG Version; const PCAUTOMATION_TABLE* AutomationTable; ULONG PinDescriptorSize, PinCount; const PCPIN_DESCRIPTOR* Pins; ULONG NodeDescriptorSize, NodeCount; const PCNODE_DESCRIPTOR* Nodes; ULONG ConnectionCount; const PCCONNECTION_DESCRIPTOR* Connections; ULONG CategoryCount; const GUID* Categories; } PCFILTER_DESCRIPTOR, *PPCFILTER_DESCRIPTOR;
#define KUNK public: virtual NTSTATUS NTAPI QueryInterface(REFIID, PVOID*) = 0; virtual ULONG NTAPI AddRef() = 0; virtual ULONG NTAPI Release() = 0;
struct __declspec(novtable) KUnknown { KUNK };
#define IUnknown KUnknown
#define PUNKNOWN KUnknown*
struct IResourceList; typedef IResourceList* PRESOURCELIST;
#define M(x) virtual NTSTATUS NTAPI x = 0
#define V(x) virtual VOID NTAPI x = 0
struct __declspec(novtable) IPort : IUnknown { M(Init(PVOID, PVOID, PUNKNOWN, PUNKNOWN, PRESOURCELIST)); }; typedef IPort* PPORT;
struct IPortWaveRT; typedef IPortWaveRT* PPORTWAVERT; struct IPortTopology; typedef IPortTopology* PPORTTOPOLOGY;
struct __declspec(novtable) IPortWaveRTStream : IUnknown {
    virtual PMDL NTAPI AllocatePagesForMdl(PHYSICAL_ADDRESS, SIZE_T) = 0; virtual PMDL NTAPI AllocateContiguousPagesForMdl(PHYSICAL_ADDRESS, SIZE_T) = 0;
    virtual PVOID NTAPI MapAllocatedPages(PMDL, MEMORY_CACHING_TYPE) = 0; V(UnmapAllocatedPages(PVOID, PMDL)); V(FreePagesFromMdl(PMDL)); }; typedef IPortWaveRTStream* PPORTWAVERTSTREAM;
struct __declspec(novtable) IMiniport : IUnknown { M(GetDescription(PPCFILTER_DESCRIPTOR*)); M(DataRangeIntersection(ULONG, PKSDATARANGE, PKSDATARANGE, ULONG, PVOID, PULONG)); };
struct __declspec(novtable) IMiniportTopology : IMiniport { M(Init(PUNKNOWN, PRESOURCELIST, PPORTTOPOLOGY)); };
struct __declspec(novtable) IMiniportWaveRTStream : IUnknown { M(SetFormat(PKSDATAFORMAT)); M(SetState(KSSTATE)); M(GetPosition(PKSAUDIO_POSITION));
    M(AllocateAudioBuffer(ULONG, PMDL*, PULONG, PULONG, MEMORY_CACHING_TYPE*)); V(FreeAudioBuffer(PMDL, ULONG)); V(GetHWLatency(PKSRTAUDIO_HWLATENCY));
    M(GetPositionRegister(PKSRTAUDIO_HWREGISTER)); M(GetClockRegister(PKSRTAUDIO_HWREGISTER)); }; typedef IMiniportWaveRTStream* PMINIPORTWAVERTSTREAM;
struct __declspec(novtable) IMiniportWaveRTStreamNotification : IMiniportWaveRTStream { M(AllocateBufferWithNotification(ULONG, ULONG, PMDL*, PULONG, PULONG, MEMORY_CACHING_TYPE*));
    V(FreeBufferWithNotification(PMDL, ULONG)); M(RegisterNotificationEvent(PKEVENT)); M(UnregisterNotificationEvent(PKEVENT)); };
struct __declspec(novtable) IMiniportWaveRT : IMiniport { M(Init(PUNKNOWN, PRESOURCELIST, PPORTWAVERT)); M(NewStream(PMINIPORTWAVERTSTREAM*, PPORTWAVERTSTREAM, ULONG, BOOLEAN, PKSDATAFORMAT)); M(GetDeviceDescription(PDEVICE_DESCRIPTION)); };
struct __declspec(novtable) IAdapterPowerManagement : IUnknown { V(PowerChangeState(POWER_STATE)); M(QueryPowerChangeState(POWER_STATE)); M(QueryDeviceCapabilities(PDEVICE_CAPABILITIES)); };
// GUIDs so para distinguir dentro do teste; os verdadeiros vem do WDK.
#define FAKE(n, k) static const GUID n = { 0xFA4E0000 + k, 0, 0, { 0 } }
#define IID_IUnknown Fake_IUnknown
FAKE(Fake_IUnknown, 1); FAKE(IID_IMiniport, 2); FAKE(IID_IMiniportWaveRT, 3); FAKE(IID_IMiniportWaveRTStream, 4); FAKE(IID_IMiniportWaveRTStreamNotification, 5);
FAKE(IID_IMiniportTopology, 6); FAKE(IID_IAdapterPowerManagement, 7); FAKE(CLSID_PortWaveRT, 8); FAKE(CLSID_PortTopology, 9);
typedef NTSTATUS (*PCPFNSTARTDEVICE)(PDEVICE_OBJECT, PIRP, PRESOURCELIST);
NTSTATUS PcInitializeAdapterDriver(PDRIVER_OBJECT, PUNICODE_STRING, DRIVER_ADD_DEVICE*);
NTSTATUS PcAddAdapterDevice(PDRIVER_OBJECT, PDEVICE_OBJECT, PCPFNSTARTDEVICE, ULONG, ULONG);
NTSTATUS PcNewPort(PPORT*, REFCLSID);
NTSTATUS PcRegisterSubdevice(PDEVICE_OBJECT, PWSTR, PUNKNOWN);
NTSTATUS PcRegisterPhysicalConnection(PDEVICE_OBJECT, PUNKNOWN, ULONG, PUNKNOWN, ULONG);
NTSTATUS PcRegisterAdapterPowerManagement(PUNKNOWN, PVOID);
