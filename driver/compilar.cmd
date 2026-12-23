@echo off
rem Compila o driver com o pacote WDK do NuGet extraido em ..\wdk\pkg (Microsoft.Windows.WDK.x64 10.0.26100.6584),
rem o SDK 10.0.26100 e o Visual Studio 2022. NAO assina e NAO instala nada. Saida em driver\saida.
rem   compilar.cmd            compila e monta o pacote
rem   compilar.cmd analise    compila com a analise estatica do compilador
setlocal
cd /d "%~dp0"
set V=10.0.26100.0
if not defined WDK set "WDK=%~dp0..\wdk\pkg\c"
set "SDK=%ProgramFiles(x86)%\Windows Kits\10"
if not exist "%WDK%\Include\%V%\km\portcls.h" echo WDK nao encontrado em "%WDK%". & exit /b 1
if not exist "%SDK%\Include\%V%\shared\ntdef.h" echo SDK %V% nao encontrado. & exit /b 1
if not defined VCToolsInstallDir call "%ProgramFiles%\Microsoft Visual Studio\2022\Community\VC\Auxiliary\Build\vcvars64.bat" >nul 2>nul || exit /b 1
set OUT=saida
if not exist %OUT%\obj mkdir %OUT%\obj
rem So cabecalhos de kernel: nada do CRT nem do Windows em modo usuario.
set "INCLUDE=%WDK%\Include\%V%\km;%WDK%\Include\%V%\km\crt;%WDK%\Include\%V%\shared;%SDK%\Include\%V%\shared"
set "LIB=%WDK%\Lib\%V%\km\x64"
set DEF=/D_WIN64 /D_AMD64_ /DAMD64 /DUNICODE /D_UNICODE /D_WIN32_WINNT=0x0A00 /DWINVER=0x0A00 /DWINNT=1 /DNTDDI_VERSION=0x0A00000E /DDEPRECATE_DDK_FUNCTIONS=1 /DNDEBUG
set EXTRA=
if /i "%1"=="analise" set EXTRA=/analyze /analyze:external- /analyze:plugin "%WDK%\bin\%V%\x64\DRIVERS.dll"
cl /nologo /c /kernel /std:c++17 /W4 /WX /O2 /Oi /Oy- /GS /guard:cf /GF /Gy /GR- /Zp8 /Zi /Zc:wchar_t /Zc:inline /Zc:threadSafeInit- /external:W0 /external:I "%WDK%\Include\%V%\km" /external:I "%SDK%\Include\%V%\shared" %DEF% %EXTRA% /Fo%OUT%\obj\ /Fd%OUT%\obj\vc.pdb adapter.cpp cable.cpp wave.cpp topology.cpp || exit /b 1
set "INCLUDE=%SDK%\Include\%V%\um;%SDK%\Include\%V%\shared;%WDK%\Include\%V%\um;%WDK%\Include\%V%\shared;%SDK%\Include\%V%\ucrt;%VCToolsInstallDir%include"
rc /nologo /fo %OUT%\obj\NitidoVirtualMic.res NitidoVirtualMic.rc || exit /b 1
link /nologo /DRIVER /KERNEL /SUBSYSTEM:NATIVE,10.00 /ENTRY:GsDriverEntry /NODEFAULTLIB /MACHINE:X64 /RELEASE /DEBUG /OPT:REF /OPT:ICF /INCREMENTAL:NO /guard:cf /WX /MERGE:_TEXT=.text /MERGE:_PAGE=PAGE /SECTION:INIT,d /OUT:%OUT%\NitidoVirtualMic.sys /PDB:%OUT%\NitidoVirtualMic.pdb %OUT%\obj\adapter.obj %OUT%\obj\cable.obj %OUT%\obj\wave.obj %OUT%\obj\topology.obj %OUT%\obj\NitidoVirtualMic.res BufferOverflowFastFailK.lib ntoskrnl.lib hal.lib wmilib.lib portcls.lib stdunk.lib libcntpr.lib ks.lib ksguid.lib || exit /b 1
rem Pacote: confere o INF com as regras da Microsoft e gera o catalogo (ainda sem assinatura).
if not exist %OUT%\pacote mkdir %OUT%\pacote
copy /y %OUT%\NitidoVirtualMic.sys %OUT%\pacote >nul || exit /b 1
copy /y NitidoVirtualMic.inf %OUT%\pacote >nul || exit /b 1
"%WDK%\tools\%V%\x64\infverif.exe" /h %OUT%\pacote\NitidoVirtualMic.inf || exit /b 1
"%WDK%\bin\%V%\x86\Inf2Cat.exe" /driver:%OUT%\pacote /os:10_CO_X64,10_NI_X64,10_GE_X64 /uselocaltime || exit /b 1
echo Compilado: driver\saida\NitidoVirtualMic.sys (sem assinatura; nao instale neste PC)
