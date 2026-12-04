<p align="center">
  <img src="assets/logo.png" width="96" height="96" alt="zapret2" />
</p>

<h1 align="center">zapret2-gpui</h1>

<p align="center">
  <a href="https://github.com/a0gzy/zapret2-gpui/releases/latest"><img src="https://img.shields.io/github/v/release/a0gzy/zapret2-gpui?style=flat&color=brightgreen&label=Release" alt="Release" /></a>
  <a href="https://github.com/a0gzy/zapret2-gpui/releases"><img src="https://img.shields.io/github/downloads/a0gzy/zapret2-gpui/total?style=flat&color=blue&label=Downloads" alt="Downloads" /></a>
  <a href="https://github.com/a0gzy/zapret2-gpui/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/a0gzy/zapret2-gpui/ci.yml?style=flat&label=CI" alt="CI" /></a>
</p>

<p align="center">
  YouTube, Discord и заблокированные сайты без VPN. Весь обход работает у вас на компьютере.<br/>
  <a href="https://github.com/a0gzy/zapret2-gpui/releases/latest"><b>Скачать последнюю версию</b></a>
</p>

<p align="center">
  <img src="docs/guide/home.png" width="860" alt="Главное окно zapret2" />
</p>

Внутри — движок [zapret2](https://github.com/bol-van/zapret2) от bol-van. Он обманывает DPI: систему провайдера, которая разглядывает трафик и обрывает соединения с запрещёнными сайтами. Программа даёт к нему понятное окно: одна кнопка, чтобы включить обход, автоподбор стратегии под вашего провайдера и сторож, который сам переключит стратегию, если провайдер подкрутил блокировки.

Это нативная версия [zapret2-gui](https://github.com/mqclass/zapret2-gui): интерфейс переписан на gpui (движок интерфейса редактора Zed), без браузера внутри.

> **Только отсюда.** Программа распространяется только через релизы этого репозитория. Если zapret2-gpui предлагают скачать в другом месте, это не мы, внутри может быть что угодно.

## Быстрый старт

Нужны Windows 10 или 11, 64 бита.

1. Откройте [страницу релизов](https://github.com/a0gzy/zapret2-gpui/releases/latest) и скачайте `zapret2-v<версия>-win64.zip`. Распакуйте куда угодно, например в `C:\zapret2`.
2. Запустите `zapret2.exe` и согласитесь на запрос прав администратора: они нужны драйверу, через который идёт обход.
3. Нажмите круглую кнопку на главной. Обход включится на стратегии по умолчанию (Flowseal ALT14).
4. Если что-то не открывается, зайдите в **«Тест конфигов»**, выберите режим **«Домены, как в ByeByeDPI»**, отметьте стратегии Flowseal и запустите тест. Лучшую стратегию можно включить прямо из результатов.
5. Включите **«Запускать при входе в Windows»** в «Настройки → Программа», чтобы обход включался сам.

Крестик сворачивает окно в трей, обход при этом продолжает работать. Полностью выключить программу — «Выход» в меню значка в трее.

**Подробная справка со скриншотами: [docs/GUIDE.md](docs/GUIDE.md).** В программе она открывается кнопкой «Справка» в левом меню, сразу на разделе открытого экрана.

## Возможности

- **Стратегии.** Сборник Flowseal для zapret2 (24 стратегии, обновляется с GitHub одной кнопкой), флагманская стратегия zapret2 и свои конфиги.
- **Тест конфигов.** Три режима: стандартный (HTTP, TLS, пинг) и DPI-чекер TCP 16-20 как в тесте Flowseal, проверка доменов как в ByeByeDPI.
- **Подбор.** Автоподбор лучшей стратегии под провайдера и генератор своего конфига.
- **Группы сайтов.** Своя цепочка обхода для игры или сервиса; готовые группы для YouTube, Discord, Cloudflare и других.
- **Сбор адресов.** Показывает, к каким адресам подключается программа, чтобы добавить их в группу.
- **Смарт DNS и ИИ.** Открывает ChatGPT, Claude, Gemini, Spotify и другие сервисы, закрытые для России со своей стороны: только их домены идут через DoH-сервер.
- **IP-список и игровой фильтр.** Переключатели из service.bat Flowseal: к каким адресам и портам применяется обход.
- **Сторож.** Сам меняет стратегию, если провайдер изменил блокировки.
- **Диагностика и журнал.** Проверка сервисов и любого сайта, авто-доктор сети, журнал с поиском.
- **Обновления.** Проверка в один клик из левого меню, установка из программы.

## Как это устроено

- `zapret2.exe` — окно программы (egui) и значок в трее.
- `zapret2-svc.exe` — фоновая служба. Держит обход, когда окно закрыто, и прибирает за собой драйвер после выключения.
- `bin\winws2.exe` — движок zapret2 от bol-van, он и обрабатывает трафик.
- `bin\WinDivert64.sys` — драйвер перехвата трафика, поэтому нужны права администратора. **Скрытый драйвер** (папка `bin\monkey`) — тот же драйвер под другим именем службы («Monkey»), чтобы античиты игр не ругались на WinDivert; DLL собирается из исходников WinDivert с патчем, подробности — в [docs/THIRD_PARTY_NOTICES.md](docs/THIRD_PARTY_NOTICES.md).
- `strategies\`, `lists\` — стратегии и списки доменов.

Обновления приходят сами: программа раз в 6 часов смотрит релизы на GitHub и предлагает обновиться. Архив проверяется по SHA256, папка программы заменяется целиком с откатом при ошибке, ваши списки и настройки сохраняются.

## Сборка из исходников

Нужны Rust stable и C/C++ toolchain (MSVC из Visual Studio Build Tools или MinGW-w64).

```powershell
git clone https://github.com/a0gzy/zapret2-gpui.git
cd zapret2-gpui
powershell -ExecutionPolicy Bypass -File scripts\build_gpui.ps1
```

Скрипт скачает движок (`setup_binaries.ps1`, закреплённые релизы со сверкой SHA256), соберёт DLL скрытого драйвера, программу и положит в `dist\gpui\` папку программы, портативный архив и `SHA256SUMS.txt`. Без Visual Studio сборка идёт через GNU-тулчейн Rust и MinGW-w64: `-MingwBin <путь к mingw64\bin>`; компилятор шейдеров из Windows SDK при этом заменяет `tools\fxc-shim`. Прежнее окно на egui собирается `scripts\build_dist.ps1`.

Релиз: поднимите версию в `app/Cargo.toml` и запушьте тег `v<версия>` — GitHub Actions соберёт архив и опубликует релиз, а установленные копии программы предложат обновиться.

Ключи запуска:

- `--autostart` — старт свёрнутым в трей и включение обхода на последней стратегии (его ставит задача автозапуска);
- `--unpack` — только распаковать встроенный движок рядом с exe и выйти;
- `--screenshot-tour <папка>` — пройти по всем экранам и сохранить PNG каждого. Так сняты скриншоты этого README; обход и проверки при этом не запускаются.

[План развития](ROADMAP.md) · [Архитектура](docs/ARCHITECTURE.md)

## Откуда берутся бинарники

В репозитории скомпилированных файлов нет. При сборке `setup_binaries.ps1` скачивает движок и данные из официальных релизов [zapret2](https://github.com/bol-van/zapret2/releases) (v1.0.8) и [zapret-discord-youtube](https://github.com/Flowseal/zapret-discord-youtube/releases) (1.10.4), контрольная сумма SHA256 каждого архива записана в скрипте: не совпала — сборка останавливается. Движок разделения по приложениям `winws2-split.exe` берётся из [форка zapret2](https://github.com/mqclass/zapret2) с закреплённой суммой. DLL скрытого драйвера собирается из исходников WinDivert v2.2.2 (закреплён коммит) с патчем из `scripts\windivert-monkey.patch`, а сам `.sys` — неизменённый подписанный драйвер.

## Нашли баг?

[Создайте обращение](https://github.com/a0gzy/zapret2-gpui/issues/new/choose). Самое полезное, что можно приложить: версию программы, вашего провайдера, лог автоподбора и диагностический пакет с вкладки «Диагностика».

## Спасибо

- [bol-van](https://github.com/bol-van/zapret2) — движок zapret2 и сам метод обхода DPI.
- [mqclass](https://github.com/mqclass/zapret2-gui) — автор оригинального zapret2-gui, на котором построена эта программа: служба, движок, автоподбор, классификатор блокировок и Telegram-мост.
- [Flowseal](https://github.com/Flowseal/zapret-discord-youtube) — стратегии, списки доменов и тест конфигов.
- [ByeByeDPI](https://github.com/romanvht/ByeByeDPI) — проверка доменов и наборы сайтов для неё.
- [kinlay0](https://github.com/kinlay0/zapret2-discord-youtube-strats) — сборник стратегий сообщества, из него взяты цепочки для генератора конфигов.
- [basil00](https://github.com/basil00/WinDivert) — драйвер WinDivert.

## Лицензия

[MIT](LICENSE).
