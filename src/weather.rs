use serde::Deserialize;
use reqwest;


type BoxErr = Box<dyn std::error::Error + Send>;

fn err(msg: impl Into<String>) -> BoxErr {
    Box::new(std::io::Error::new(std::io::ErrorKind::Other, msg.into()))
}

/// reqwest errors print their URL; strip it so a key in the query string
/// can never reach the UI or the VR overlay.
fn http_err(e: reqwest::Error) -> BoxErr {
    Box::new(e.without_url())
}

#[derive(Clone, Deserialize)]
struct Location {
    latitude: f64,
    longitude: f64,
    #[serde(default)]
    city: String,
}

#[derive(Deserialize)]
struct IpWhoResponse {
    success: bool,
    #[serde(default)]
    message: String,
    #[serde(flatten)]
    location: Option<Location>,
}

/// IP geolocation over HTTPS, looked up once per run (the IP-derived location
/// does not change while the app is open) and retried until it succeeds.
async fn current_location() -> Result<Location, BoxErr> {
    static CACHED: std::sync::OnceLock<Location> = std::sync::OnceLock::new();
    if let Some(loc) = CACHED.get() {
        return Ok(loc.clone());
    }
    let resp: IpWhoResponse = reqwest::get("https://ipwho.is/")
        .await
        .map_err(http_err)?
        .json()
        .await
        .map_err(http_err)?;
    match resp.location {
        Some(loc) if resp.success => Ok(CACHED.get_or_init(|| loc).clone()),
        _ => {
            let msg = if resp.message.is_empty() { "Unknown error" } else { &resp.message };
            println!("[ERROR] IP location lookup failed: {}", msg);
            Err(err(format!("IP location error: {}", msg)))
        }
    }
}

pub struct WeatherResult {
    pub location: String,
    pub temp: Option<f64>,
    pub status: String,
}


pub async fn get_weather_for_current_location(api_key_input: Option<String>) -> Result<WeatherResult, BoxErr> {
    // Step 1: Get location from IP
    let resp = current_location().await?;
    let api_key = match api_key_input {
        Some(ref key) if !key.trim().is_empty() => key.trim().to_string(),
        _ => match crate::secrets::get(crate::secrets::WEATHER_API_KEY) {
            Some(key) => key,
            None => {
                return Err(err("No API key found. Open Settings → Weather API and paste your OpenWeatherMap key."));
            }
        },
    };
    // Step 2: Fetch weather using OpenWeatherMap REST API
    let url = format!(
        "https://api.openweathermap.org/data/2.5/weather?lat={}&lon={}&appid={}&units=metric",
        resp.latitude, resp.longitude, api_key
    );
    let weather_resp = reqwest::get(&url).await.map_err(http_err)?;
    let status = weather_resp.status();
    let text = weather_resp.text().await.map_err(http_err)?;
    if !status.is_success() {
        println!("[ERROR] Weather API request failed with status: {}", status);
        return Err(err(format!("Weather API error: {}\n{}", status, text)));
    }
    let json: serde_json::Value = serde_json::from_str(&text).map_err(|e| Box::new(e) as BoxErr)?;
    let temp = json["main"]["temp"].as_f64();
    let weather = json["weather"][0]["description"].as_str().unwrap_or("");
    let city = json["name"].as_str().unwrap_or(&resp.city);
    let status = if temp.is_some() {
        // Location and temperature are separate fields; keep status to the
        // description ("Overcast clouds") so the UI doesn't repeat them.
        let mut chars = weather.chars();
        match chars.next() {
            Some(first) => first.to_uppercase().chain(chars).collect(),
            None => String::new(),
        }
    } else {
        format!("Temperature data not available for {}", city)
    };
    Ok(WeatherResult {
        location: city.to_string(),
        temp,
        status,
    })
}
