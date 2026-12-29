//! The words built-in widgets show, in the app's languages: `{word.memory}`.

/// Key, then English, Turkish, Spanish, Russian, Chinese, Arabic, Persian and French.
const WORDS: &[(&str, [&str; 8])] = &[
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
            "Processeur",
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
            "Mémoire",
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
            "Graphismes",
        ],
    ),
    (
        "disk",
        [
            "Disk",
            "Disk",
            "Disco",
            "Диск",
            "磁盘",
            "القرص",
            "دیسک",
            "Disque",
        ],
    ),
    (
        "free",
        [
            "free",
            "boş",
            "libre",
            "свободно",
            "可用",
            "متاح",
            "آزاد",
            "libre",
        ],
    ),
    (
        "used",
        [
            "used",
            "dolu",
            "usado",
            "занято",
            "已用",
            "مستخدم",
            "پر",
            "utilisé",
        ],
    ),
    (
        "network",
        [
            "Network",
            "Ağ",
            "Red",
            "Сеть",
            "网络",
            "الشبكة",
            "شبکه",
            "Réseau",
        ],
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
            "Réception",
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
            "Envoi",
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
            "Batterie",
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
            "En charge",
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
            "Sans batterie",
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
            "Allumé depuis",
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
            "Rien en lecture",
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
            "En lecture",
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
            "En pause",
        ],
    ),
    (
        "days",
        ["days", "gün", "días", "дней", "天", "يوم", "روز", "jours"],
    ),
    (
        "hours",
        [
            "hours",
            "saat",
            "horas",
            "часов",
            "小时",
            "ساعة",
            "ساعت",
            "heures",
        ],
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
            "minutes",
        ],
    ),
    (
        "today",
        [
            "Today",
            "Bugün",
            "Hoy",
            "Сегодня",
            "今天",
            "اليوم",
            "امروز",
            "Aujourd’hui",
        ],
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
            "Semaine",
        ],
    ),
    (
        "month",
        [
            "Month",
            "Ay",
            "Mes",
            "Месяц",
            "本月",
            "الشهر",
            "ماه",
            "Mois",
        ],
    ),
    (
        "year",
        ["Year", "Yıl", "Año", "Год", "今年", "السنة", "سال", "Année"],
    ),
    (
        "day",
        ["Day", "Gün", "Día", "День", "日", "يوم", "روز", "Jour"],
    ),
    (
        "until",
        ["until", "kaldı", "para", "до", "距离", "حتى", "تا", "avant"],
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
            "Nouvel An",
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
            "Ressenti",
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
            "Humidité",
        ],
    ),
    (
        "wind",
        [
            "Wind",
            "Rüzgâr",
            "Viento",
            "Ветер",
            "风速",
            "الرياح",
            "باد",
            "Vent",
        ],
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
            "Lever du soleil",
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
            "Coucher du soleil",
        ],
    ),
    (
        "moon",
        ["Moon", "Ay", "Luna", "Луна", "月亮", "القمر", "ماه", "Lune"],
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
            "Total",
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
            "En attente de la météo",
        ],
    ),
    (
        "clear",
        [
            "Clear",
            "Açık",
            "Despejado",
            "Ясно",
            "晴",
            "صافٍ",
            "صاف",
            "Dégagé",
        ],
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
            "Partiellement nuageux",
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
            "Nuageux",
        ],
    ),
    (
        "fog",
        [
            "Fog",
            "Sisli",
            "Niebla",
            "Туман",
            "雾",
            "ضباب",
            "مه",
            "Brouillard",
        ],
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
            "Bruine",
        ],
    ),
    (
        "rain",
        [
            "Rain",
            "Yağmurlu",
            "Lluvia",
            "Дождь",
            "雨",
            "مطر",
            "باران",
            "Pluie",
        ],
    ),
    (
        "snow",
        [
            "Snow", "Karlı", "Nieve", "Снег", "雪", "ثلج", "برف", "Neige",
        ],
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
            "Orage",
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
        "fr" => 7,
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
        assert_eq!(word("fr", "memory"), Some("Mémoire"));
        assert_eq!(word("fr-CH", "rain"), Some("Pluie"));
        assert_eq!(word("de-DE", "rain"), Some("Rain"));
        assert_eq!(word("tr", "nonsense"), None);
    }
}
