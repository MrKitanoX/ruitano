// Entrada do driver e montagem do dispositivo. PnP, energia e descarga ficam com o PortCls.
#define NITIDO_DEFINE_GUIDS
#include "nitido.h"

extern "C" DRIVER_INITIALIZE DriverEntry;
static DRIVER_ADD_DEVICE AddDevice;

enum { SubRenderWave, SubRenderTopo, SubCaptureWave, SubCaptureTopo, SubCount };

// Cria o port, inicializa com o miniport e registra. "name" e a reference string do INF: nunca mudar,
// o Windows identifica o dispositivo de audio por ela.
static NTSTATUS InstallSubdevice(PDEVICE_OBJECT device, PIRP irp, PRESOURCELIST resources, PWSTR name, REFGUID portClass, PUNKNOWN miniport, PUNKNOWN* outPort)
{
    PPORT port = nullptr;
    NTSTATUS st = PcNewPort(&port, portClass);
    if (!NT_SUCCESS(st)) return st;
    st = port->Init(device, irp, miniport, nullptr, resources);
    if (NT_SUCCESS(st)) st = PcRegisterSubdevice(device, name, port);
    if (NT_SUCCESS(st)) *outPort = port;                    // a referencia passa para quem chamou
    else port->Release();
    return st;
}

static NTSTATUS StartDevice(PDEVICE_OBJECT device, PIRP irp, PRESOURCELIST resources)
{
    static WCHAR nameRW[] = L"WaveRender", nameRT[] = L"TopologyRender", nameCW[] = L"WaveCapture", nameCT[] = L"TopologyCapture";
    static const struct { PWSTR name; Direction dir; bool wave; } subs[SubCount] = {
        { nameRW, DirRender, true }, { nameRT, DirRender, false }, { nameCW, DirCapture, true }, { nameCT, DirCapture, false },
    };
    PUNKNOWN ports[SubCount] = {};
    CCable* cable = nullptr;
    NTSTATUS st = CCable::Create(&cable);
    for (int i = 0; NT_SUCCESS(st) && i < SubCount; ++i) {
        PUNKNOWN mini = nullptr;
        st = subs[i].wave ? CreateWaveMiniport(cable, subs[i].dir, &mini) : CreateTopologyMiniport(subs[i].dir, &mini);
        if (!NT_SUCCESS(st)) break;
        st = InstallSubdevice(device, irp, resources, subs[i].name, subs[i].wave ? CLSID_PortWaveRT : CLSID_PortTopology, mini, &ports[i]);
        mini->Release();                                    // o port guarda a dele
    }
    if (NT_SUCCESS(st)) st = PcRegisterPhysicalConnection(device, ports[SubRenderWave], WaveRenderPinBridge, ports[SubRenderTopo], TopoPinIn);
    if (NT_SUCCESS(st)) st = PcRegisterPhysicalConnection(device, ports[SubCaptureTopo], TopoPinOut, ports[SubCaptureWave], WaveCapturePinBridge);
    if (NT_SUCCESS(st)) st = PcRegisterAdapterPowerManagement(cable, device);
    // Em falha, o PnP remove o dispositivo e o PortCls solta o que ja estava registrado.
    for (int i = 0; i < SubCount; ++i) if (ports[i]) ports[i]->Release();
    if (cable) cable->Release();
    return st;
}

_Use_decl_annotations_
static NTSTATUS AddDevice(PDRIVER_OBJECT driver, PDEVICE_OBJECT pdo)
{
    return PcAddAdapterDevice(driver, pdo, StartDevice, SubCount, 0);
}

_Use_decl_annotations_
extern "C" NTSTATUS DriverEntry(PDRIVER_OBJECT driver, PUNICODE_STRING registryPath)
{
    return PcInitializeAdapterDriver(driver, registryPath, AddDevice);
}
