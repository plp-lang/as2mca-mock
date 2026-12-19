# История изменений

Формат основан на [Keep a Changelog](https://keepachangelog.com/ru/1.0.0/)

## [0.2.0] - 2026-12-19

### Добавлено

- Поддержка команд представлений `ViewDataGet`, `ViewDataCountGet`, `ViewDataCountGetCancelable`, `ViewDataSumColumnsGet`, `ViewDataSumColumnsGetCancelable`, `ViewDataStatisticsOnColumnGet` и `ViewDataStatisticsOnColumnGetCancelable` [@Falldot].
- Поддержка опроса и отмены заданий представлений: `ViewDataJobPing`, `ViewDataCountJobPing`, `ViewDataStatisticsOnColumnJobPing` и `ViewDataJobDelete` [@Falldot].
- Поддержка чтения CLOB и BLOB (`CLOBLoad`, `BLOBLoad`), истории состояний объекта и значений его реквизитов (`ObjectStatesHistoryGet`, `ObjectValuesHistoryGet`) [@Falldot].

### Изменено

- Для новых команд и `ViewDataGetCancelable` сервер записывает и воспроизводит исходные XML-ответы, включая ошибки протокола. Для `ViewDataGetCancelable` сохранено чтение записей старого формата [@Falldot].
- Для разбора входящих XML-запросов используются типы из `as2mca-api` 0.5.0, обновлены и другие зависимости [@Falldot].
- Расширен список версий компонентов, с которыми тестировался сервер [@Falldot].

## [0.1.0] - 2026-08-10

### Добавлено

- Первый выпуск mock-сервера для СП 2 MCA АБС ЦФТ: проксирование запросов, запись ответов в дисковый кэш и их автономное воспроизведение [@Falldot].
- Docker-образ, маршрут `/health` и корректное завершение работы сервера [@Falldot].
