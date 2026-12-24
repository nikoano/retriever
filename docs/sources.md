# Зеркала пакетов и файлов

[English](en/sources.md) · [Русский](sources.md) · [简体中文](zh-CN/sources.md)

В настройках клиентов вместо `mirror.example.com` нужно указать домен зеркала. В примере HTTPS-запросы принимает внешний reverse proxy на той же машине. Он должен передавать `Authorization` и исходный путь, включая экранированные символы. Для ссылок на архивы Retriever использует внешний адрес из `publicUrl`. Адрес указывается без пути и завершающего слеша.

```yaml
mirror:
  listen: 127.0.0.1:8081
  publicUrl: https://mirror.example.com
  auth:
    password: ${MIRROR_PASSWORD}
  sources:
    helm:
      argo: https://argoproj.github.io/argo-helm/
    fixed:
      node: https://nodejs.org/dist/
upstreams:
  - type: direct
```

Retriever поддерживает три способа адресации.

- **Явный путь** работает с общим логином `reader`. Например, `/maven/org/…`.
- **Специальный логин** выбирает источник при запросах от корня. Например, клиент с логином `maven` может обращаться к `/org/…`. У всех логинов один пароль. При конфликте логина и явного пути запрос отклоняется.
- **Распознавание по запросу** доступно для файлов GitHub Releases, ряда Maven-артефактов, Go Modules и NuGet. Если настроен единственный репозиторий Helm, его индекс доступен по `/index.yaml`. Явные пути предпочтительны для клиентов, которые запрашивают файлы разных типов или хранят только один набор учётных данных на домен.

Для закрытой сети можно указать `mirror.auth.enabled: false`. Тогда для npm и PyPI обязательны явные префиксы. При работе через HTTPS с авторизацией для пароля подходит хранилище учётных данных клиента или файл, доступный только владельцу. Пароль нельзя включать в исходный код или URL.

## Выделенные источники и публикация

У общего зеркала по-прежнему доступны только чтение и скачивание. Если клиенту нужна собственная учётная запись или публикация пакетов, добавьте объект в `mirror.sources.<формат>.<имя>`. Имя служит ключом в конфигурации. Клиент подключается к корню выделенного адреса. Обычные строки URL для `helm` и `fixed` сохраняют прежние пути на общем зеркале.

```yaml
mirror:
  listen: 0.0.0.0:443
  publicUrl: https://mirror.example.com
  tls:
    mode: manual
    cert: /certs/fullchain.pem
    key: /certs/key.pem
  auth:
    password: ${MIRROR_PASSWORD}
  sources:
    oci:
      hub:
        url: https://registry-1.docker.io/
        host: hub.mirror.example.com
        auth: {mode: passthrough}
        push: true
      team:
        url: https://registry.example.org/
        port: 5443
        auth: {mode: passthrough}
        push: true
        tokenUrl: https://registry.example.org/auth
        ca: /certs/team-ca.pem
        allowedIps: [10.20.0.4/32]
    maven:
      releases:
        url: https://nexus.example.org/repository/releases/
        port: 5444
        auth:
          mode: service
          username: reader
          password: ${NEXUS_PASSWORD}
    npm:
      team:
        url: https://npm.example.org/
        host: npm.mirror.example.com
        auth: {mode: passthrough}
        push: true
upstreams:
  - type: direct
```

Для каждого объекта укажите ровно один параметр. Можно сочетать оба способа в одном экземпляре.

- `host` — полное доменное имя в нижнем регистре на основном порту зеркала. Настройте DNS и один сертификат `manual`, охватывающий основной домен и все дополнительные имена.
- `port` — отдельный порт на IP из `listen` с доменом из `publicUrl`. Например, Maven доступен на `https://mirror.example.com:5444/`. Опубликуйте дополнительные порты контейнера или Service. Если все выделенные источники используют порты, подходит и `tls.mode: auto` с доступным извне портом 443.

Для выделенных источников HTTPS обязателен на обеих сторонах. TLS клиента принимает сам Retriever. При наличии балансировщика подходит сквозная передача TCP. Существующий HTTP-вход за внешним TLS-терминатором подходит для общего зеркала без выделенных источников. При наличии выделенных источников заголовок `Host` должен соответствовать внешнему имени и порту. Неизвестный адрес или несовпадение порта даёт HTTP 421.

| `auth.mode` | Чем входит клиент | Что получает источник |
|---|---|---|
| `anonymous` по умолчанию | Пароль зеркала, если проверка включена | Запрос без учётных данных |
| `service` | Обязательный пароль зеркала | Пара `username` и `password` для Basic либо `token` для Bearer. Для Cargo и RubyGems токен передаётся без префикса |
| `passthrough` | Учётные данные самого источника | Авторизация клиента. Кто может читать без входа, решает источник |

При `service` все владельцы пароля зеркала получают одинаковый доступ к чтению. Выдавайте сервисной учётке минимум прав. При `passthrough` пароль зеркала не проверяется. Используйте отдельные адреса для разных учётных записей. Retriever видит переданные секреты при обработке HTTPS. Не отправляйте токен зеркала на выделенный адрес с `passthrough`. Для всех выделенных источников дисковый кеш отключён, ответы помечаются `private, no-store`.

`url` задаёт HTTPS-корень репозитория без учётных данных, параметров и фрагмента. Для внутреннего сервера можно указать `allowedIps` в CIDR. Тогда все разрешённые адреса сервера, включая службу токенов и адрес загрузки, должны входить в указанные сети. Без списка допускаются только публичные IP. Поле `ca` задаёт файл доверенных корневых сертификатов PEM вместо встроенных корней. Проверка имени сервера сохраняется. Внешним клиентам нужен сертификат самого зеркала.

Каждый отдельный порт отображается в [статистике](dashboard.md) своим входом. Источники с разными именами на одном порту делят его счётчики.

### Публикация

Запись разрешена только с `auth.mode: passthrough` и `push: true`, если у клиента есть необходимые права в источнике. По умолчанию `push: false`. DELETE запрещён. Запись может перезаписать существующий тег или версию, если это разрешено репозиторием. Retriever не хранит опубликованные артефакты и не повторяет запись при обрыве.

| Формат | URL и клиент |
|---|---|
| `oci` | [Docker и Helm OCI](containers.md). Укажите корень реестра без `/v2/` |
| `maven`, `gradle` | В `url` укажите каталог конкретного репозитория. Для `mvn deploy` или `gradle publish` укажите выделенный адрес и включите запись. В примере Maven доступен только на чтение |
| `npm` | Корень npm-реестра. Для публикации JSON с архивом в Base64 должен поместиться в 64 МиБ |
| `pypi` | База до `/simple/`. pip использует `/simple/`, Twine отправляет POST на `/`. Если URL загрузки другой, задайте его полностью в `uploadUrl` |
| `cargo` | Разреженный индекс с `config.json` в корне или в `/index/`, публикация в `/api/v1/crates/new` |
| `nuget` | Общий корень индекса и публикации. Поддерживаются PUT в `/api/v2/package` или `/v2/package` и `X-NuGet-ApiKey` |
| `gems` | POST в `/api/v1/gems` |

Для приведённого примера npm задайте в `.npmrc` адрес и токен. Команду публикации выполняйте только в каталоге подготовленного пакета.

```ini
@example:registry=https://npm.mirror.example.com/
//npm.mirror.example.com/:_authToken=${NPM_TOKEN}
```

```sh
npm publish --registry=https://npm.mirror.example.com/
```

Только чтение доступно для `helm` с HTTP-индексом, `fixed`, `go`, `composer`, `debian`, `ubuntu`, `alpine`, `rpm` и путей скачивания `github` Releases. Используйте отдельный корень репозитория. Ссылки на пакеты и API в метаданных должны находиться в пределах настроенной базы. Внешние каталоги, интерактивный вход через браузер и произвольные API публикации не поддерживаются. Для удалённых пакетов, требующих нескольких доменов, проверьте весь цикл загрузки с вашим клиентом.

## Адреса

| Путь от корня | Специальный логин | Что доступно |
|---|---|---|
| `/maven/` | `maven` | Maven Central |
| `/gradle/` | `gradle` | Gradle Plugin Portal, формат Maven |
| `/gradle-distributions/` | `gradle-distributions` | Архивы и контрольные суммы Gradle Wrapper |
| `/npm/` | `npm` | Метаданные публичного npm и tarball |
| `/pypi/simple/` | `pypi` | PyPI Simple API в HTML и JSON, файлы с files.pythonhosted.org |
| `/helm/argo/` | `helm-argo` | HTTP-репозиторий Helm из примера |
| `/cargo/` | `cargo` | Разреженный индекс crates.io и архивы |
| `/go/` | `go` | proxy.golang.org |
| `/nuget/v3/index.json` | `nuget` | Индекс NuGet v3, метаданные и nupkg |
| `/gems/` | `gems` | RubyGems |
| `/composer/` | `composer` | Метаданные Composer 2 на Packagist, zipball с GitHub |
| `/debian/`, `/debian-security/` | `debian`, `debian-security` | Debian и обновления безопасности |
| `/ubuntu/`, `/ubuntu-security/`, `/ubuntu-ports/` | `ubuntu`, `ubuntu-security`, `ubuntu-ports` | Ubuntu, обновления безопасности и порты |
| `/alpine/` | `alpine` | Alpine APK |
| `/rpm/` | `rpm` | Fedora, каталог `/pub/fedora/linux/` |
| `/github/` | `github` | Файлы GitHub Releases |
| `/fixed/node/` | `fixed-node` | Файлы Node.js из примера |

### GitHub Releases и фиксированные источники

Для файлов релизов можно заменить только домен GitHub. В примерах `curl` запросит пароль интерактивно.

```sh
curl -fu reader -O https://mirror.example.com/argoproj/argo-helm/releases/download/argo-cd-8.5.7/argo-cd-8.5.7.tgz
curl -fu reader -O https://mirror.example.com/fixed/node/v22.0.0/SHASUMS256.txt
```

Поддерживаются пути `/<owner>/<repo>/releases/download/<tag>/<file>` и `/<owner>/<repo>/releases/latest/download/<file>`. Ссылка должна вести на отдельный файл релиза. Ссылки на ветки и файлы из дерева Git не поддерживаются.

Для других сайтов со статическими файлами адрес каталога HTTPS задаётся в `mirror.sources.fixed.<имя>`. Retriever добавляет к нему оставшуюся часть пути. Клиент не может сменить адрес назначения, передать строку запроса или перейти по редиректу за пределы каталога. Содержимое файлов не изменяется. Каталог доступен всем пользователям зеркала, поэтому в нём не должно быть закрытых данных.

Если путь одновременно подходит для GitHub Releases и для настроенного `/fixed/<имя>/` или `/helm/<имя>/`, приоритет у настроенного источника. Для GitHub укажите явный префикс, например `/github/fixed/node/releases/download/v1/test.bin`.

## Несколько логинов на одном домене

Для одного домена проще использовать логин `reader`, общий пароль и явные пути, например `/npm/`, `/pypi/simple/`, `/maven/` и `/gradle/`. Специальный логин удобен, когда в клиенте можно задать только корневой URL и этому URL соответствует один источник.

Логин в Basic Auth помогает выбрать источник. Он не ограничивает права на конкретный репозиторий. У `reader` и `admin` одинаковый доступ. Bearer и токен Cargo передают только пароль, поэтому источник выбирается по пути. Для OCI нужен общий логин. Если имя специального логина противоречит явному пути, Retriever возвращает HTTP 400, а на `/v2/` со специальным логином — 403. Неверный пароль или неизвестный логин дают 401.

Проверка с одним хостом и портом показала, что выбор учётных данных зависит от клиента. Результаты относятся к указанным версиям и способам хранения.

| Клиент | Наблюдение | Рекомендация |
|---|---|---|
| curl 8.5.0 и pip 25.1 | При двух строках `machine` с одинаковым именем в одном `.netrc` curl выбрал первую, pip — последнюю. При перестановке строк изменились оба логина. | Одна запись `machine` с логином `reader`. Источник указывается в URL. |
| npm 11.19.1 | В `.npmrc` Basic для `/npm/` имел приоритет над Basic для корня. Из двух одинаковых настроек `_auth` действовала последняя. С `_authToken` отправлялся Bearer. | Привязать токен к `//mirror.example.com/npm/`. |
| Maven 3.8.7 | При смене ID репозитория в двух отдельных запусках Maven запрашивал один и тот же родительский POM по одному URL с разными логинами из `settings.xml`. | Разделить записи `server` по ID. При использовании зеркала важен ID зеркала. |
| Gradle 9.7.1 | Два репозитория с одним URL в одной сборке отправили разные логины при HEAD, но один из логинов попал в GET обоих артефактов. При разных префиксах каждый запрос получил ожидаемый логин. | Для зависимостей и плагинов использовать разные URL с `/maven/` и `/gradle/`. |
| Helm 3.19.0 | Два имени HTTP-репозитория с одинаковым URL сохранили свои логины. При `helm repo update` оба пришли на один путь `/index.yaml`. | Отдельное имя для каждого репозитория. Для OCI действуют настройки реестра. |
| Docker CLI 29.10.0 | В чистом профиле без credential helper повторный вход как `admin` заменил запись `reader` в `auths` для того же адреса. | Один `docker login` с общим логином. Реестр выбирается [по имени образа](containers.md). |

[Локальный тест](../tests/logins.py) требует Linux, Python 3 и изолированной сети. При необходимости он запускает `unshare` и `ip` по тем же [правилам изоляции](../tests/load.md#изоляция), что и тест нагрузки. Команды выполняются из корня проекта.

```sh
cargo build --release --locked
python3 tests/logins.py --binary target/release/retriever
```

По умолчанию тест запускает найденные в `PATH` клиенты. Можно явно выбрать их через `--clients curl pip npm helm mvn gradle docker`. Для Docker CLI нужен `openssl`, для Maven и Gradle — JDK. Тест использует временные профили и случайный пароль. Retriever обслуживает два заранее подготовленных объекта по одному и тому же пути в зависимости от логина, проверяет отказы и принимает вход Docker по HTTPS. Остальные клиенты обращаются к локальной заглушке репозитория, которая проверяет заголовок `Authorization` и выводит только метод, путь и имя тестового логина или схему Bearer. Для повторяющихся записей тест показывает фактический выбор клиента, поскольку он может меняться от версии к версии.

## Настройка клиентов

### Maven и Gradle

В `~/.m2/settings.xml` нужно добавить записи в существующие секции `mirrors` и `servers`. Идентификаторы зеркала и сервера должны совпадать.

```xml
<settings>
  <mirrors>
    <mirror>
      <id>retriever</id>
      <mirrorOf>central</mirrorOf>
      <url>https://mirror.example.com/maven/</url>
    </mirror>
  </mirrors>
  <servers>
    <server>
      <id>retriever</id>
      <username>reader</username>
      <password>${env.MIRROR_PASSWORD}</password>
    </server>
  </servers>
</settings>
```

В Gradle репозитории плагинов и зависимостей задаются в `settings.gradle.kts`.

```kotlin
pluginManagement {
    repositories {
        maven("https://mirror.example.com/gradle/") {
            credentials {
                username = "reader"
                password = System.getenv("MIRROR_PASSWORD")
            }
        }
    }
}
dependencyResolutionManagement {
    repositories {
        maven("https://mirror.example.com/maven/") {
            credentials {
                username = "reader"
                password = System.getenv("MIRROR_PASSWORD")
            }
        }
    }
}
```

Для Gradle Wrapper при изменении адреса в `gradle-wrapper.properties` важно сохранить имя архива используемой версии и проверенную контрольную сумму `distributionSha256Sum`. Пример адреса — `distributionUrl=https\://mirror.example.com/gradle-distributions/gradle-8.14.2-bin.zip`. Авторизация Wrapper настраивается [отдельно](https://docs.gradle.org/current/userguide/gradle_wrapper.html#sec:authenticated_download).

### npm и pip

В пользовательском `.npmrc` токен привязывается к пути реестра.

```ini
registry=https://mirror.example.com/npm/
//mirror.example.com/npm/:_authToken=${MIRROR_PASSWORD}
```

Общий адрес зеркала принимает только запросы на чтение. Для публикации нужен выделенный источник npm с `auth.mode: passthrough` и `push: true`. Вход через `npm login` и отправка отчётов `npm audit` не поддерживаются. Если в lock-файле указаны URL других хостов, клиент может загрузить зависимости напрямую.

У переписанных метаданных npm нет `ETag`. Если реестр ответил на GET или HEAD кодом 200, Retriever вернёт 412 для `If-Match` с конкретным тегом и 304 для `If-None-Match: *`. Условия `If-Match: *` и `If-None-Match` с конкретным тегом не меняют код ответа.

Для pip учётные данные хранятся в `~/.netrc` с правами `0600`. Пример записи — `machine mirror.example.com login reader password <пароль>`. В Windows файл называется `_netrc`. Следующая команда скачивает пакет без зависимостей.

```sh
python3 -m pip download --index-url https://mirror.example.com/pypi/simple/ --no-deps pip
```

В HTML-индексе PyPI Retriever меняет ссылки в атрибутах `href` элементов `a`, `area`, `link` и `base`. Обычный текст, комментарии, содержимое скриптов и другие атрибуты, например `data-href`, остаются без изменений.

### Helm

```sh
printf '%s' "$MIRROR_PASSWORD" | helm repo add retriever-argo https://mirror.example.com/helm/argo/ --username reader --password-stdin
helm pull retriever-argo/argo-cd --version 8.5.7
```

Каждому источнику соответствует собственный индекс. Retriever переписывает ссылки на архивы внутри настроенного каталога и на файлы GitHub Releases. Версии, для которых в индексе нет ни одной такой ссылки, отфильтровываются. Индекс изменяется, поэтому подпись файла `index.yaml` не сохраняется. Архивы передаются без изменений.

### Argo CD

Для HTTP-чарта в `mirror.sources.helm` нужна запись `podinfo: https://stefanprodan.github.io/podinfo/`. В Argo CD нужно создать Secret репозитория и Application. Пароль подставляется через принятый в проекте механизм доставки секретов. Если сертификат зеркала выдан внутренним центром сертификации, доверенный сертификат CA нужно добавить в [argocd-tls-certs-cm](https://argo-cd.readthedocs.io/en/stable/operator-manual/declarative-setup/#repositories-using-self-signed-tls-certificates-or-are-signed-by-custom-ca) по имени хоста.

```yaml
apiVersion: v1
kind: Secret
metadata:
  name: retriever-podinfo
  namespace: argocd
  labels:
    argocd.argoproj.io/secret-type: repository
type: Opaque
stringData:
  type: helm
  name: retriever-podinfo
  url: https://mirror.example.com/helm/podinfo/
  username: reader
  password: REPLACE_ME
---
apiVersion: argoproj.io/v1alpha1
kind: Application
metadata:
  name: podinfo
  namespace: argocd
spec:
  project: default
  source:
    repoURL: https://mirror.example.com/helm/podinfo/
    chart: podinfo
    targetRevision: 6.7.1
    helm:
      values: |
        replicaCount: 1
  destination:
    server: https://kubernetes.default.svc
    namespace: app
  syncPolicy:
    automated: {}
```

Пример рассчитан на существующий namespace `app` и проект, который разрешает указанные источник и назначение. Для другого кластера в `destination.server` нужно указать его зарегистрированный адрес.

Для того же чарта в **OCI** адрес `mirror.example.com/ghcr.io/stefanprodan/charts` без схемы указывается в обоих полях — `stringData.url` и `spec.source.repoURL`. В `stringData` нужно добавить `enableOCI: "true"` и сохранить `type: helm`. Секция `mirror.sources.helm` для OCI не требуется.

Argo CD загружает через зеркало сам чарт. Образы из полученных манифестов скачивает среда выполнения контейнеров на узлах. Для неё [зеркало настраивается отдельно](containers.md).

### Cargo и Go

Для Cargo нужны следующие секции в `~/.cargo/config.toml`.

```toml
[source.crates-io]
replace-with = "retriever"

[source.retriever]
registry = "sparse+https://mirror.example.com/cargo/"

[registries.retriever]
index = "sparse+https://mirror.example.com/cargo/"
credential-provider = "cargo:token"
```

Токен реестра Cargo передаётся через `CARGO_REGISTRIES_RETRIEVER_TOKEN`. Для Go можно использовать `.netrc` и `GOPROXY=https://mirror.example.com/go/`. При стандартном значении `GOSUMDB` Retriever передаёт запросы проверки контрольных сумм через тот же выход к `sum.golang.org`. Клиент Go самостоятельно проверяет ответы.

### NuGet, RubyGems и Composer

В список источников NuGet нужно добавить `https://mirror.example.com/nuget/v3/index.json`, а в настройках источника указать логин и пароль. HTTPS нужен даже при отключённой авторизации, поскольку NuGet может отклонить HTTP при обращении к метаданным проверки подписей.

В RubyGems источником пакетов служит `https://mirror.example.com/gems/`. Для Composer 2 нужны репозиторий типа `composer` с адресом `https://mirror.example.com/composer/` и учётные данные HTTP Basic для домена зеркала. Для скачивания архивов через зеркало Composer нужен ZIP-модуль PHP или утилита unzip. Иначе клиент может перейти к клонированию из Git.

### Системные репозитории

В настройках клиента меняется только базовый URL. Имя дистрибутива, архитектура, компоненты и параметры доверия к подписям остаются прежними.

- APT для Debian — `https://mirror.example.com/debian/` и `https://mirror.example.com/debian-security/`. Для авторизации в каталоге `/etc/apt/auth.conf.d/` нужен файл с правами `0600` и учётными данными для домена зеркала.
- APK — `https://mirror.example.com/alpine/v3.24/main`. Для клиента без поддержки авторизации подойдёт отдельное зеркало в закрытой сети.
- DNF для Fedora — `baseurl=https://mirror.example.com/rpm/releases/$releasever/Everything/$basearch/os/`. В настройках соответствующего репозитория вместо `metalink` нужно указать этот `baseurl`.

## Ограничения

- Метаданные, которые нужно переписать, обрабатываются в памяти. Предельный размер одного такого документа — 64 МиБ, в том числе после распаковки gzip. Пакеты и архивы передаются потоком.
- Конфигурация зеркала не меняет адреса Git-зависимостей, внешние загрузки из скриптов установки и произвольные URL в lock-файлах.
- В Composer предусмотрены ссылки на GitHub zipball. Другие внешние хосты архивов, сервисы аудита и Git-клоны могут требовать прямого доступа.
- Разрешения исходящего транспорта, учётные данные клиента зеркала и доступ к источнику проверяются независимо. Встроенные источники рассчитаны на публичные пакеты.
