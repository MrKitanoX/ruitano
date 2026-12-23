// IMITACAO minima do WDK para checar tipos e exercitar o driver em modo usuario. NAO e o WDK: as assinaturas
// foram transcritas da documentacao publica. Compilar aqui nao prova que compila com o WDK.
#pragma once
#define WIN32_NO_STATUS
#include <windows.h>
#undef WIN32_NO_STATUS
#include <ntstatus.h>
#include <mmreg.h>
#include <mmsystem.h>
#include <intrin.h>
#define NT_SUCCESS(s) (((NTSTATUS)(s)) >= 0)
#ifndef _NTDEF_
typedef LONG NTSTATUS;
#endif
typedef LARGE_INTEGER PHYSICAL_ADDRESS;
typedef UCHAR KIRQL; typedef KIRQL* PKIRQL;
// KSPIN_LOCK ja existe no winnt.h (ULONG_PTR); aqui guarda um SRWLOCK.
struct KEVENT { volatile LONG sets; }; typedef KEVENT* PKEVENT;
struct MDL { ULONG ByteCount; BYTE* mem; bool mapped; }; typedef MDL* PMDL;
struct DEVICE_OBJECT; typedef DEVICE_OBJECT* PDEVICE_OBJECT;
struct DRIVER_OBJECT; typedef DRIVER_OBJECT* PDRIVER_OBJECT;
struct IRP; typedef IRP* PIRP;
struct UNICODE_STRING; typedef UNICODE_STRING* PUNICODE_STRING;
struct DEVICE_CAPABILITIES; typedef DEVICE_CAPABILITIES* PDEVICE_CAPABILITIES;
typedef enum { MmNonCached, MmCached, MmWriteCombined } MEMORY_CACHING_TYPE;
typedef union { SYSTEM_POWER_STATE SystemState; DEVICE_POWER_STATE DeviceState; } POWER_STATE;
typedef struct { ULONG Version; BOOLEAN Master, ScatterGather, DemandMode, AutoInitialize, Dma32BitAddresses, IgnoreCount, Reserved1, Dma64BitAddresses; ULONG BusNumber, DmaChannel; int InterfaceType, DmaWidth, DmaSpeed; ULONG MaximumLength, DmaPort; } DEVICE_DESCRIPTION, *PDEVICE_DESCRIPTION;
enum { DEVICE_DESCRIPTION_VERSION1 = 1, PNPBus = 15 };
struct EX_TIMER; typedef EX_TIMER* PEX_TIMER;
typedef VOID EXT_CALLBACK(PEX_TIMER, PVOID); typedef EXT_CALLBACK* PEXT_CALLBACK;
#define EX_TIMER_HIGH_RESOLUTION 4
#define MAXULONG 0xFFFFFFFFul
#define POOL_FLAG_NON_PAGED 0x40ull
extern "C" typedef NTSTATUS DRIVER_INITIALIZE(PDRIVER_OBJECT, PUNICODE_STRING);
typedef NTSTATUS DRIVER_ADD_DEVICE(PDRIVER_OBJECT, PDEVICE_OBJECT);
PVOID ExAllocatePool2(ULONG64, SIZE_T, ULONG);
void ExFreePoolWithTag(PVOID, ULONG);
PEX_TIMER ExAllocateTimer(PEXT_CALLBACK, PVOID, ULONG);
BOOLEAN ExSetTimer(PEX_TIMER, LONGLONG due, LONGLONG period, PVOID);
BOOLEAN ExCancelTimer(PEX_TIMER, PVOID);
BOOLEAN ExDeleteTimer(PEX_TIMER, BOOLEAN, BOOLEAN, PVOID);
LARGE_INTEGER KeQueryPerformanceCounter(PLARGE_INTEGER);
inline void KeInitializeSpinLock(PKSPIN_LOCK l) { InitializeSRWLock((PSRWLOCK)l); }
inline void KeAcquireSpinLock(PKSPIN_LOCK l, PKIRQL q) { AcquireSRWLockExclusive((PSRWLOCK)l); *q = 0; }
inline void KeReleaseSpinLock(PKSPIN_LOCK l, KIRQL) { ReleaseSRWLockExclusive((PSRWLOCK)l); }
LONG KeSetEvent(PKEVENT, LONG, BOOLEAN);
inline ULONG MmGetMdlByteCount(PMDL m) { return m->ByteCount; }
