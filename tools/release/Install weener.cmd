@echo off
rem Installs weener into Steam from this folder (a weener release). Steam is closed first and
rem started again afterwards. Adds secur32.dll and the weener folder to the Steam folder.
echo weener installs into your Steam folder. Steam will be closed and started again.
choice /C YN /M "Continue"
if errorlevel 2 exit /b 1
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0install.ps1" -CloseSteam -StartSteam
echo.
pause
