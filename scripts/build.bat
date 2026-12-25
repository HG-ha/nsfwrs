@echo off
setlocal enabledelayedexpansion
pushd "%~dp0.."
echo === Building nsfwrs single-file releases ===

if exist dist rmdir /s /q dist
mkdir dist\cpu dist\gpu

:: Build CPU
echo [1/4] Building CPU version...
cargo build -p nsfwrs-cli --release --no-default-features --features cpu --target-dir target-cpu
if errorlevel 1 (echo BUILD FAILED & exit /b 1)
copy /Y target-cpu\release\nsfwrs.exe dist\cpu\nsfwrs-cpu.exe >nul

:: Build GPU
echo [2/4] Building GPU version...
cargo build -p nsfwrs-cli --release --no-default-features --features gpu --target-dir target-gpu
if errorlevel 1 (echo BUILD FAILED & exit /b 1)
copy /Y target-gpu\release\nsfwrs.exe dist\gpu\nsfwrs-gpu.exe >nul

:: UPX compress
echo [3/4] Compressing with UPX...
upx --best --lzma dist\cpu\nsfwrs-cpu.exe >nul 2>&1
upx --best --lzma dist\gpu\nsfwrs-gpu.exe >nul 2>&1

:: Report sizes
echo [4/4] Done!
echo.
echo === Release Sizes ===
for %%f in (dist\cpu\nsfwrs-cpu.exe dist\gpu\nsfwrs-gpu.exe) do (
    powershell -Command "Write-Host ('{0,-30} {1,8:N2} MB' -f '%%~nxf', ((Get-Item '%%f').Length/1MB))"
)
echo.
echo Files are in dist\
