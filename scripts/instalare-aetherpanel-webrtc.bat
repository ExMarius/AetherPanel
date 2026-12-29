@echo off
rem AetherPanel WebRTC test installer (Windows).
rem Copies the test client JAR into the Minecraft mods folder.
rem Place this file in the same folder as aetherpanel-community-0.1.0.jar and double-click it.

setlocal
set "JAR=%~dp0aetherpanel-community-0.1.0.jar"
set "MC=%APPDATA%\.minecraft"

echo.
echo === AetherPanel WebRTC - instalare de test ===
echo.

if not exist "%JAR%" (
    echo EROARE: nu gasesc aetherpanel-community-0.1.0.jar langa acest script.
    echo Pune scriptul in acelasi folder cu fisierul JAR si incearca din nou.
    goto :fail
)

if not exist "%MC%\versions" (
    echo EROARE: nu gasesc Minecraft in "%MC%".
    echo Porneste o data launcherul Minecraft, cu profilul Fabric 1.21.1, apoi incearca din nou.
    goto :fail
)

if not exist "%MC%\mods" mkdir "%MC%\mods"
copy /Y "%JAR%" "%MC%\mods\" >nul
if errorlevel 1 (
    echo EROARE: nu am putut copia JAR-ul in "%MC%\mods".
    goto :fail
)
echo OK: JAR-ul a fost copiat in "%MC%\mods".

rem Fabric API is required by the mod. This script does not download it.
dir /b "%MC%\mods\fabric-api*.jar" >nul 2>&1
if errorlevel 1 (
    echo ATENTIE: nu am gasit Fabric API in "%MC%\mods".
    echo Descarca "Fabric API" pentru Minecraft 1.21.1 si pune fisierul .jar in acelasi folder.
)

rem The mod needs Java 21.
java -version 2>&1 | findstr /i "\"21" >nul
if errorlevel 1 (
    echo ATENTIE: nu am gasit Java 21 in PATH.
    echo Instaleaza Java 21 (Temurin 21 de pe adoptium.net) si seteaza-l in launcher, daca jocul nu porneste.
)

echo.
echo Gata. Porneste profilul Fabric 1.21.1 si deschide o lume.
echo Apasa Esc: trebuie sa apara butonul "WebRTC community (experimental)".
echo.
pause
exit /b 0

:fail
echo.
pause
exit /b 1
