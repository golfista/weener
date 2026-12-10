@echo off
rem Removes weener from Steam (secur32.dll and the weener folder). Steam is closed first and
rem started again afterwards. Your Epic sign-ins in weener are deleted with the folder.
echo This removes weener from Steam, including your Epic sign-ins in weener. Steam will be closed and started again.
echo Epic games you installed stay on disk; uninstall them in Steam first if you want them gone.
choice /C YN /M "Continue"
if errorlevel 2 exit /b 1
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0uninstall.ps1" -CloseSteam -StartSteam
echo.
pause
