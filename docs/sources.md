# Зеркала пакетов и файлов

Укажи клиентам свой домен вместо `mirror.example.com`. В этом примере HTTPS принимает внешний reverse proxy на той же машине. Он должен передавать `Authorization` и исходный путь, включая экранированные символы. В `publicUrl` укажи внешний адрес без пути и завершающего слеша. По нему Retriever строит ссылки на архивы.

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

Выбери один из способов адресации.

- **Явный путь** работает с общим логином `reader`. Например, `/maven/org/…`.
- **Специальный логин** выбирает источник при запросах от корня. Например, клиент с логином `maven` может обращаться к `/org/…`. У всех логинов один пароль. При конфликте логина и явного пути запрос отклоняется.
- **Распознавание по запросу** доступно для файлов GitHub Releases, ряда Maven-артефактов, Go Modules и NuGet. Если настроен единственный репозиторий Helm, его индекс доступен по `/index.yaml`. Для клиентов, которые запрашивают несколько разных типов файлов или хранят одни учётные данные на домен, выбирай явные пути.

Для закрытой сети можно указать `mirror.auth.enabled: false`. Тогда для npm и PyPI обязательны явные префиксы. При работе через HTTPS с авторизацией используй хранилища учётных данных клиентов или файлы, доступные только владельцу. Не добавляй пароль в исходники и URL.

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

Для других сайтов со статическими файлами задай `mirror.sources.fixed.<имя>`. Retriever добавляет остаток пути к настроенному каталогу HTTPS. Внешний клиент не может сменить адрес назначения, передать строку запроса или уйти по редиректу за пределы того же каталога. Содержимое файлов не изменяется. Выбирай каталог без закрытых данных, доступный всем пользователям зеркала.

## Настройка клиентов

### Maven и Gradle

В `~/.m2/settings.xml` добавь элементы в существующие секции `mirrors` и `servers`. Идентификаторы должны совпадать.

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

Для Gradle укажи в `settings.gradle.kts` репозитории плагинов и зависимостей.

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

Для самого Wrapper в `gradle-wrapper.properties` сохрани имя архива своей версии и проверенную `distributionSha256Sum`. Пример адреса — `distributionUrl=https\://mirror.example.com/gradle-distributions/gradle-8.14.2-bin.zip`. Авторизация Wrapper настраивается [отдельно](https://docs.gradle.org/current/userguide/gradle_wrapper.html#sec:authenticated_download).

### npm и pip

В пользовательском `.npmrc` привяжи токен к пути реестра.

```ini
registry=https://mirror.example.com/npm/
//mirror.example.com/npm/:_authToken=${MIRROR_PASSWORD}
```

Зеркало принимает запросы на чтение. Публикация, `npm login` и отправка отчёта `npm audit` через него не поддерживаются. Зависимости с URL на другие хосты в lock-файле могут идти напрямую.

Для pip сохрани учётные данные в `~/.netrc` с правами `0600`. Например, строка `machine mirror.example.com login reader password <пароль>`. В Windows используй файл `_netrc`. Пример загрузки файла приведён ниже.

```sh
python3 -m pip download --index-url https://mirror.example.com/pypi/simple/ --no-deps pip
```

### Helm

```sh
printf '%s' "$MIRROR_PASSWORD" | helm repo add retriever-argo https://mirror.example.com/helm/argo/ --username reader --password-stdin
helm pull retriever-argo/argo-cd --version 8.5.7
```

Каждому источнику соответствует собственный индекс. Retriever переписывает ссылки на архивы внутри настроенного каталога и на файлы GitHub Releases. Версии, для которых в индексе нет ни одной такой ссылки, отфильтровываются. Индекс изменяется, поэтому подпись файла `index.yaml` не сохраняется. Архивы передаются без изменений.

### Argo CD

Для HTTP-чарта добавь в `mirror.sources.helm` запись `podinfo: https://stefanprodan.github.io/podinfo/`. В Argo CD создай Secret репозитория и Application. Подставь пароль через свой механизм доставки секретов. Если сертификат зеркала выдан внутренним центром сертификации, добавь доверенный CA в [argocd-tls-certs-cm](https://argo-cd.readthedocs.io/en/stable/operator-manual/declarative-setup/#repositories-using-self-signed-tls-certificates-or-are-signed-by-custom-ca) по имени хоста.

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

Пример рассчитан на существующий namespace `app` и проект, который разрешает указанные источник и назначение. Для другого кластера укажи его зарегистрированный адрес в `destination.server`.

Для того же чарта в **OCI** укажи `mirror.example.com/ghcr.io/stefanprodan/charts` без схемы и в `stringData.url`, и в `spec.source.repoURL`. Добавь в `stringData` поле `enableOCI: "true"`, оставив `type: helm`. Секция `mirror.sources.helm` для OCI не требуется.

Argo CD загружает через зеркало сам чарт. Образы из полученных манифестов скачивает контейнерный runtime на нодах. Для него [зеркало настраивается отдельно](containers.md).

### Cargo и Go

Для Cargo добавь эти секции в `~/.cargo/config.toml`.

```toml
[source.crates-io]
replace-with = "retriever"

[source.retriever]
registry = "sparse+https://mirror.example.com/cargo/"

[registries.retriever]
index = "sparse+https://mirror.example.com/cargo/"
credential-provider = "cargo:token"
```

Передай токен реестра через `CARGO_REGISTRIES_RETRIEVER_TOKEN`. Для Go можно использовать `.netrc` и `GOPROXY=https://mirror.example.com/go/`. При стандартном значении `GOSUMDB` Retriever передаёт запросы проверки контрольных сумм через тот же выход к `sum.golang.org`. Клиент Go самостоятельно проверяет ответы.

### NuGet, RubyGems и Composer

Для NuGet укажи URL `https://mirror.example.com/nuget/v3/index.json` в списке источников и в настройках источника задай логин и пароль. Используй HTTPS даже при отключённой авторизации. NuGet может отклонить HTTP при обращении к метаданным проверки подписей.

В RubyGems задай `https://mirror.example.com/gems/` как источник пакетов. В Composer 2 укажи репозиторий типа `composer` с адресом `https://mirror.example.com/composer/` и учётные данные HTTP Basic для домена зеркала. Для скачивания архивов через зеркало Composer нужен ZIP-модуль PHP или утилита unzip. Иначе клиент может перейти к клонированию из Git.

### Системные репозитории

Замени в существующих настройках клиента только базовый URL. Сохрани имя дистрибутива, архитектуру, компоненты и параметры доверия к подписям.

- APT для Debian — `https://mirror.example.com/debian/` и `https://mirror.example.com/debian-security/`. Для авторизации задай учётные данные по домену в `/etc/apt/auth.conf.d/` с правами `0600`.
- APK — `https://mirror.example.com/alpine/v3.24/main`. Для клиента без поддержки авторизации используй отдельное зеркало в закрытой сети.
- DNF для Fedora — `baseurl=https://mirror.example.com/rpm/releases/$releasever/Everything/$basearch/os/`. Замени `metalink` соответствующего репозитория этим `baseurl`.

## Ограничения

- Метаданные, которые нужно переписать, обрабатываются в памяти. Предельный размер одного такого документа — 64 МиБ, в том числе после распаковки gzip. Пакеты и архивы передаются потоком.
- Конфигурация зеркала не меняет адреса Git-зависимостей, внешние загрузки из скриптов установки и произвольные URL в lock-файлах.
- В Composer предусмотрены ссылки на GitHub zipball. Другие внешние хосты архивов, сервисы аудита и Git-клоны могут требовать прямого доступа.
- Разрешения исходящего транспорта, учётные данные клиента зеркала и доступ к источнику проверяются независимо. Встроенные источники рассчитаны на публичные пакеты.
