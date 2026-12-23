@echo off
rem Compila e roda os testes em modo usuario com o Visual Studio 2022. Nao precisa do WDK e nao gera driver.
setlocal
cd /d "%~dp0"
if not defined VCToolsInstallDir call "%ProgramFiles%\Microsoft Visual Studio\2022\Community\VC\Auxiliary\Build\vcvars64.bat" >nul || exit /b 1
set OUT=%TEMP%\nitido-driver-test
if not exist "%OUT%" mkdir "%OUT%"
set F=/nologo /std:c++17 /EHsc /W4 /WX /O2 /Zi /D_CRT_SECURE_NO_WARNINGS /Fo"%OUT%\\" /Fd"%OUT%\t.pdb"
cl %F% core_test.cpp /Fe"%OUT%\core_test.exe" /link /INCREMENTAL:NO || exit /b 1
"%OUT%\core_test.exe" || exit /b 1
rem Codigo real do driver sobre um kernel de mentira (mock\), sem excecoes de aviso.
cl %F% /DUNICODE /Imock driver_test.cpp ..\adapter.cpp ..\cable.cpp ..\wave.cpp ..\topology.cpp /Fe"%OUT%\driver_test.exe" /link /INCREMENTAL:NO || exit /b 1
"%OUT%\driver_test.exe" || exit /b 1
echo Tudo certo.
