@echo off
chcp 65001 >nul
setlocal
title Fetch3D - Yerel Sunucu
color 0B
cd /d "%~dp0"

set "PORT=8080"
set "URL=http://127.0.0.1:%PORT%"

where node >nul 2>&1
if errorlevel 1 (
  echo.
  echo [HATA] Node.js bulunamadi. Lutfen https://nodejs.org adresinden kurun.
  echo.
  pause
  exit /b 1
)

echo 
echo   Fetch3D - Yerel Web Sunucusu
echo   Adres: %URL%
echo 
echo.

netstat -ano | findstr /r /c:":%PORT% .*LISTENING" >nul 2>&1
if not errorlevel 1 (
  echo Sunucu zaten %URL% adresinde calisiyor. Tarayici aciliyor...
  start "" "%URL%"
  timeout /t 2 /nobreak >nul
  exit /b 0
)

echo Sunucu baslatiliyor... Durdurmak icin Ctrl+C veya pencereyi kapatin.
echo.
start "" /b cmd /c "timeout /t 1 /nobreak >nul & start "" "%URL%""
node serve.js

if errorlevel 1 (
  echo.
  echo [HATA] Sunucu beklenmedik sekilde durdu.
  pause
)
