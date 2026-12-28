//! The words built-in widgets show, in the app's languages: `{word.memory}`.

/// Key, then English, Turkish, Spanish, Russian, Chinese, Arabic and Persian.
const WORDS: &[(&str, [&str; 7])] = &[
    (
        "processor",
        [
            "Processor",
            "İşlemci",
            "Procesador",
            "Процессор",
            "处理器",
            "المعالج",
            "پردازنده",
        ],
    ),
    (
        "memory",
        [
            "Memory",
            "Bellek",
            "Memoria",
            "Память",
            "内存",
            "الذاكرة",
            "حافظه",
        ],
    ),
    (
        "graphics",
        [
            "Graphics",
            "Grafik",
            "Gráficos",
            "Графика",
            "显卡",
            "الرسومات",
            "گرافیک",
        ],
    ),
    (
        "disk",
        ["Disk", "Disk", "Disco", "Диск", "磁盘", "القرص", "دیسک"],
    ),
    (
        "free",
        ["free", "boş", "libre", "свободно", "可用", "متاح", "آزاد"],
    ),
    (
        "used",
        ["used", "dolu", "usado", "занято", "已用", "مستخدم", "پر"],
    ),
    (
        "network",
        ["Network", "Ağ", "Red", "Сеть", "网络", "الشبكة", "شبکه"],
    ),
    (
        "download",
        [
            "Download",
            "İndirme",
            "Descarga",
            "Загрузка",
            "下载",
            "تنزيل",
            "دانلود",
        ],
    ),
    (
        "upload",
        [
            "Upload",
            "Yükleme",
            "Subida",
            "Отдача",
            "上传",
            "رفع",
            "آپلود",
        ],
    ),
    (
        "battery",
        [
            "Battery",
            "Pil",
            "Batería",
            "Батарея",
            "电池",
            "البطارية",
            "باتری",
        ],
    ),
    (
        "charging",
        [
            "Charging",
            "Şarjda",
            "Cargando",
            "Заряжается",
            "充电中",
            "قيد الشحن",
            "در حال شارژ",
        ],
    ),
    (
        "noBattery",
        [
            "No battery",
            "Pil yok",
            "Sin batería",
            "Нет батареи",
            "无电池",
            "لا بطارية",
            "بدون باتری",
        ],
    ),
    (
        "uptime",
        [
            "Running for",
            "Çalışma süresi",
            "Encendido",
            "Работает",
            "已运行",
            "مدة التشغيل",
            "مدت روشن بودن",
        ],
    ),
    (
        "nothingPlaying",
        [
            "Nothing playing",
            "Çalan bir şey yok",
            "No suena nada",
            "Ничего не играет",
            "没有播放",
            "لا شيء يعمل",
            "چیزی پخش نمی‌شود",
        ],
    ),
    (
        "playing",
        [
            "Playing",
            "Çalıyor",
            "Sonando",
            "Играет",
            "播放中",
            "قيد التشغيل",
            "در حال پخش",
        ],
    ),
    (
        "paused",
        [
            "Paused",
            "Duraklatıldı",
            "En pausa",
            "Пауза",
            "已暂停",
            "متوقف",
            "مکث",
        ],
    ),
    ("days", ["days", "gün", "días", "дней", "天", "يوم", "روز"]),
    (
        "hours",
        ["hours", "saat", "horas", "часов", "小时", "ساعة", "ساعت"],
    ),
    (
        "minutes",
        [
            "minutes",
            "dakika",
            "minutos",
            "минут",
            "分钟",
            "دقيقة",
            "دقیقه",
        ],
    ),
    (
        "today",
        ["Today", "Bugün", "Hoy", "Сегодня", "今天", "اليوم", "امروز"],
    ),
    (
        "week",
        [
            "Week",
            "Hafta",
            "Semana",
            "Неделя",
            "本周",
            "الأسبوع",
            "هفته",
        ],
    ),
    (
        "month",
        ["Month", "Ay", "Mes", "Месяц", "本月", "الشهر", "ماه"],
    ),
    (
        "year",
        ["Year", "Yıl", "Año", "Год", "今年", "السنة", "سال"],
    ),
    ("day", ["Day", "Gün", "Día", "День", "日", "يوم", "روز"]),
    (
        "until",
        ["until", "kaldı", "para", "до", "距离", "حتى", "تا"],
    ),
    (
        "newYear",
        [
            "New Year",
            "Yılbaşı",
            "Año Nuevo",
            "Новый год",
            "新年",
            "رأس السنة",
            "سال نو",
        ],
    ),
    (
        "feels",
        [
            "Feels like",
            "Hissedilen",
            "Sensación",
            "Ощущается",
            "体感",
            "المحسوسة",
            "احساس",
        ],
    ),
    (
        "humidity",
        [
            "Humidity",
            "Nem",
            "Humedad",
            "Влажность",
            "湿度",
            "الرطوبة",
            "رطوبت",
        ],
    ),
    (
        "wind",
        ["Wind", "Rüzgâr", "Viento", "Ветер", "风速", "الرياح", "باد"],
    ),
    (
        "sunrise",
        [
            "Sunrise",
            "Gün doğumu",
            "Amanecer",
            "Восход",
            "日出",
            "الشروق",
            "طلوع",
        ],
    ),
    (
        "sunset",
        [
            "Sunset",
            "Gün batımı",
            "Atardecer",
            "Закат",
            "日落",
            "الغروب",
            "غروب",
        ],
    ),
    (
        "moon",
        ["Moon", "Ay", "Luna", "Луна", "月亮", "القمر", "ماه"],
    ),
    (
        "total",
        [
            "Total",
            "Toplam",
            "Total",
            "Итого",
            "总计",
            "المجموع",
            "مجموع",
        ],
    ),
    (
        "waiting",
        [
            "Waiting for weather",
            "Hava durumu bekleniyor",
            "Esperando el tiempo",
            "Ждём погоду",
            "正在获取天气",
            "بانتظار الطقس",
            "در انتظار آب‌وهوا",
        ],
    ),
    (
        "clear",
        ["Clear", "Açık", "Despejado", "Ясно", "晴", "صافٍ", "صاف"],
    ),
    (
        "partly",
        [
            "Partly cloudy",
            "Parçalı bulutlu",
            "Intervalos nubosos",
            "Переменная облачность",
            "多云",
            "غائم جزئيًا",
            "نیمه‌ابری",
        ],
    ),
    (
        "cloudy",
        [
            "Cloudy",
            "Bulutlu",
            "Nublado",
            "Облачно",
            "阴",
            "غائم",
            "ابری",
        ],
    ),
    (
        "fog",
        ["Fog", "Sisli", "Niebla", "Туман", "雾", "ضباب", "مه"],
    ),
    (
        "drizzle",
        [
            "Drizzle",
            "Çiseleme",
            "Llovizna",
            "Морось",
            "毛毛雨",
            "رذاذ",
            "نم‌نم باران",
        ],
    ),
    (
        "rain",
        ["Rain", "Yağmurlu", "Lluvia", "Дождь", "雨", "مطر", "باران"],
    ),
    (
        "snow",
        ["Snow", "Karlı", "Nieve", "Снег", "雪", "ثلج", "برف"],
    ),
    (
        "storm",
        [
            "Thunderstorm",
            "Fırtına",
            "Tormenta",
            "Гроза",
            "雷暴",
            "عاصفة رعدية",
            "رعدوبرق",
        ],
    ),
];

/// `key` in `language` (`tr`, `zh-CN`, ...), English when the language is not one of the app's.
#[must_use]
pub fn word(language: &str, key: &str) -> Option<&'static str> {
    let column = match language.split(['-', '_']).next().unwrap_or("") {
        "tr" => 1,
        "es" => 2,
        "ru" => 3,
        "zh" => 4,
        "ar" => 5,
        "fa" => 6,
        _ => 0,
    };
    WORDS
        .iter()
        .find(|(known, _)| *known == key)
        .map(|(_, words)| words[column])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_come_in_the_apps_languages() {
        assert_eq!(word("tr", "memory"), Some("Bellek"));
        assert_eq!(word("zh-CN", "rain"), Some("雨"));
        assert_eq!(word("de-DE", "rain"), Some("Rain"));
        assert_eq!(word("tr", "nonsense"), None);
    }
}
