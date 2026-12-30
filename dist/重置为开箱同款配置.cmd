@echo off
chcp 65001 >nul
setlocal
title DeskGlaze 重置为开箱同款配置

echo [1/4] 正在退出正在运行的 DeskGlaze ...
if exist "%~dp0deskglaze.exe" (
    "%~dp0deskglaze.exe" --quit >nul 2>&1
    timeout /t 2 /nobreak >nul
)
taskkill /F /IM deskglaze.exe >nul 2>&1
timeout /t 1 /nobreak >nul

set "DG_DATA=%DESKGLAZE_DATA%"
if "%DG_DATA%"=="" set "DG_DATA=%APPDATA%\DeskGlaze"
echo [2/4] 数据目录: "%DG_DATA%"

if not exist "%DG_DATA%" mkdir "%DG_DATA%"

echo [3/4] 正在备份旧配置（保留便利贴、文件夹框、API 存档与自定义插件）...
if exist "%DG_DATA%\config.ini" (
    copy /Y "%DG_DATA%\config.ini" "%DG_DATA%\config.ini.bak" >nul
    del /F /Q "%DG_DATA%\config.ini" >nul
)
if exist "%DG_DATA%\shelf_pos.ini" (
    copy /Y "%DG_DATA%\shelf_pos.ini" "%DG_DATA%\shelf_pos.ini.bak" >nul
    del /F /Q "%DG_DATA%\shelf_pos.ini" >nul
)

echo [4/4] 正在重新启动 DeskGlaze（将自动应用开箱同款预设并智能分类桌面）...
if exist "%~dp0deskglaze.exe" (
    start "" "%~dp0deskglaze.exe"
) else (
    echo 未在当前目录找到 deskglaze.exe，请确保本脚本与 deskglaze.exe 位于同一目录。
    pause
    exit /b 1
)
echo 完成！旧配置已备份为 config.ini.bak / shelf_pos.ini.bak。
timeout /t 2 /nobreak >nul
