@echo off
rem Build and package portable green version into dist\ (paths relative to this script)
rem Note: keep this file ASCII-only with CRLF line endings so cmd.exe parses it under any codepage.
setlocal
cd /d "%~dp0"

set "PY="
where python >nul 2>nul
if not errorlevel 1 set "PY=python"
if not defined PY (
    where py >nul 2>nul
    if not errorlevel 1 set "PY=py -3"
)
if not defined PY (
    echo Python 3 not found. Please install Python 3: https://www.python.org/
    exit /b 1
)

%PY% "scripts\package.py" %*
if errorlevel 1 (
    echo Build failed.
    exit /b 1
)
