<div align="center">
  <img src="assets/ryo.png" alt="Ryo" width="128">
  <h1>Ryo Browser</h1>
  <p><strong>Лёгкий настольный браузер на Rust для Windows</strong></p>
  <p>
    <a href="https://github.com/rootgyo/ryo-browser/releases/tag/0.1beta"><img src="https://img.shields.io/github/v/release/rootgyo/ryo-browser?include_prereleases&label=release" alt="Последний релиз"></a>
    <a href="https://github.com/rootgyo/ryo-browser/actions/workflows/ci.yml"><img src="https://github.com/rootgyo/ryo-browser/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI"></a>
    <img src="https://img.shields.io/badge/platform-Windows-6478ff" alt="Windows">
    <img src="https://img.shields.io/badge/built%20with-Rust-orange" alt="Rust">
  </p>
</div>

---

Ryo — экспериментальный браузер с собственным интерфейсом и системным
**Microsoft Edge WebView2** для отображения сайтов. Это не отдельный
самостоятельный HTML-движок: веб-совместимость обеспечивает Chromium,
поставляемый с WebView2 Runtime.

## Возможности

- Вкладки, адресная строка, поиск, переходы назад и вперёд, перезагрузка и
  поиск по странице.
- Восстановление открытых вкладок и недавних посещений.
- Домашняя страница с поиском и недавней активностью.
- Настройки внешнего вида, темы, обои и размытие панели; изменения применяются
  сразу.
- Фавиконки на вкладках и в списке недавних сайтов.
- Горячие клавиши для управления вкладками и страницей.
- Локальный профиль WebView2 и сохранение настроек пользователя.

Закладки, загрузки, режим инкогнито и разрешения сайтов пока не реализованы.
Подробности о текущем состоянии проекта — в разделе
[ограничений](#текущее-состояние).

## Скачать и установить

Текущая предварительная версия: **0.1beta**.

1. Откройте [страницу релиза 0.1beta](https://github.com/rootgyo/ryo-browser/releases/tag/0.1beta).
2. Скачайте и распакуйте `Ryo-0.1beta-windows-x64.zip`.
3. Запустите `Install-Ryo.cmd`, выберите папку и нажмите **Install**.

Установщик копирует приложение в выбранную папку и создаёт ярлык в меню
«Пуск». Можно также включить ярлык на рабочем столе. Для portable-запуска
просто откройте `ryo.exe` из распакованной папки.

> Требуется Windows и установленный [Microsoft Edge WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/).

## Сборка из исходников

Нужны Windows, стабильный Rust toolchain и Microsoft Edge WebView2 Runtime.

```powershell
git clone https://github.com/rootgyo/ryo-browser.git
cd ryo-browser
cargo run
```

Проверки и релизная сборка:

```powershell
cargo test --locked
cargo build --release --locked
```

## Управление

| Клавиши | Действие |
| --- | --- |
| `Ctrl+T` / `Ctrl+W` | Новая / закрыть вкладку |
| `Ctrl+Shift+T` | Восстановить закрытую вкладку |
| `Ctrl+Tab` / `Ctrl+Shift+Tab` | Переключить вкладку |
| `Ctrl+1`–`Ctrl+8` / `Ctrl+9` | Перейти к вкладке по номеру / последней вкладке |
| `Ctrl+L` или `F6` | Перейти в адресную строку |
| `Alt+←` / `Alt+→` | Назад / вперёд |
| `F5` или `Ctrl+R` | Обновить страницу |
| `Ctrl+F`, `Ctrl+G`, `Ctrl+Shift+G` | Найти и перейти по совпадениям |
| `Ctrl++`, `Ctrl+-`, `Ctrl+0` | Изменить / сбросить масштаб |
| `F11` | Полноэкранный режим |
| `F12` или `Ctrl+Shift+I` | Инструменты разработчика |

## Данные и приватность

История, поисковые запросы, вкладки и настройки хранятся локально в
`%LOCALAPPDATA%\Ryo\browser_state.json`. Профиль сайтов и cookies WebView2
находится в `%LOCALAPPDATA%\Ryo\WebView2`. Эти данные не шифруются приложением.
История и поисковые запросы могут отображаться на домашней странице.

Ryo использует WebView2 и его сетевое поведение. Это приложение не является
анонимайзером и не обещает блокировку трекеров.

## Текущее состояние

Ryo — beta-версия для Windows. Интерфейс браузера написан на Rust, содержимое
сайтов отображает системный WebView2. Закладки, загрузки, отдельная страница
истории, режим инкогнито, разрешения сайтов, установщик с цифровой подписью и
полный набор проверок безопасности пока отсутствуют.

Лицензия в репозитории пока не указана.
