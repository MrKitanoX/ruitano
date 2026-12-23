// Declaracoes comuns do driver. Tudo fica em memoria nao paginada de proposito: o codigo e minusculo
// e o caminho de audio roda em DISPATCH_LEVEL.
#pragma once
#ifdef NITIDO_DEFINE_GUIDS
#include <initguid.h>
#endif
#include <ntddk.h>
#include <windef.h>
// Antes do ks.h: sem WAVEFORMATEX o ksmedia.h esconde KSDATAFORMAT_WAVEFORMATEX, que o portcls.h usa.
#define NOBITMAP
#include <mmreg.h>
#include <ks.h>
#include <ksmedia.h>
#include <portcls.h>
#include "cable_core.h"

#define NITIDO_TAG 'dtiN'

struct NonPaged {};
void* __cdecl operator new(size_t size, NonPaged) noexcept;
void __cdecl operator delete(void* p, NonPaged) noexcept;
void __cdecl operator delete(void* p) noexcept;
void __cdecl operator delete(void* p, size_t) noexcept;

enum Direction { DirRender = 0, DirCapture = 1 };

// O cabo: estado dos dois lados, trava, timer e relogio. Vive enquanto houver miniport ou stream.
class CCable final : public IAdapterPowerManagement
{
public:
    static NTSTATUS Create(CCable** out);

    NTSTATUS NTAPI QueryInterface(REFIID iid, PVOID* object) override;
    ULONG NTAPI AddRef() override;
    ULONG NTAPI Release() override;

    void NTAPI PowerChangeState(POWER_STATE state) override;
    NTSTATUS NTAPI QueryPowerChangeState(POWER_STATE state) override;
    NTSTATUS NTAPI QueryDeviceCapabilities(PDEVICE_CAPABILITIES caps) override;

    // Um stream por direcao. Attach falha se ja houver um.
    NTSTATUS Attach(Direction d, const nitido::Format& f);
    void Detach(Direction d);
    NTSTATUS SetFormat(Direction d, const nitido::Format& f);
    void SetBuffer(Direction d, void* va, ULONG frames, ULONG period);
    void ClearBuffer(Direction d);              // ao voltar, ninguem mais toca no buffer
    NTSTATUS SetState(Direction d, KSSTATE state);
    ULONG Position(Direction d);
    NTSTATUS AddEvent(Direction d, PKEVENT ev);
    NTSTATUS RemoveEvent(Direction d, PKEVENT ev);

private:
    CCable();
    ~CCable();
    nitido::Stream& Side(Direction d) { return d == DirRender ? m_core.render : m_core.capture; }
    ULONGLONG Now() const;
    void PumpLocked();
    void ArmLocked();
    void SignalLocked(Direction d);
    static EXT_CALLBACK OnTimer;

    static constexpr ULONG kMaxEvents = 4;
    LONG m_refs;
    KSPIN_LOCK m_lock;
    PEX_TIMER m_timer;
    ULONGLONG m_freq;
    bool m_suspended;
    nitido::Cable m_core;
    PKEVENT m_events[2][kMaxEvents];
};

NTSTATUS CreateWaveMiniport(CCable* cable, Direction d, PUNKNOWN* out);
NTSTATUS CreateTopologyMiniport(Direction d, PUNKNOWN* out);

// Pinos, na ordem das tabelas de wave.cpp e topology.cpp.
enum { WaveRenderPinStream = 0, WaveRenderPinBridge = 1 };
enum { WaveCapturePinBridge = 0, WaveCapturePinStream = 1 };
enum { TopoPinIn = 0, TopoPinOut = 1 };
