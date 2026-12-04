use serde::Deserialize;
use reqwest;


#[derive(Deserialize)]
struct IpApiResponse {
    lat: f64,
    lon: f64,
    city: String,
}

pub struct WeatherResult {
    pub location: String,
    pub temp: Option<f64>,
    pub status: String,
}


pub async fn get_weather_for_current_location(api_key_input: Option<String>) -> Result<WeatherResult, Box<dyn std::error::Error + Send>> {
    // Step 1: Get location from IP
    let raw_resp = reqwest::get("http://ip-api.com/json").await.map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send>)?;
    let text = raw_resp.text().await.map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send>)?;
    let json: serde_json::Value = serde_json::from_str(&text).map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send>)?;
    if json["status"] != "success" {
        let msg = json["message"].as_str().unwrap_or("Unknown error");
        println!("[ERROR] IP API returned error: {}", msg);
        return Err(Box::new(std::io::Error::new(std::io::ErrorKind::Other, format!("IP API error: {}", msg))) as Box<dyn std::error::Error + Send>);
    }
    let resp = IpApiResponse {
        lat: json["lat"].as_f64().ok_or_else(|| Box::new(std::io::Error::new(std::io::ErrorKind::Other, "Missing lat")) as Box<dyn std::error::Error + Send>)?,
        lon: json["lon"].as_f64().ok_or_else(|| Box::new(std::io::Error::new(std::io::ErrorKind::Other, "Missing lon")) as Box<dyn std::error::Error + Send>)?,
        city: json["city"].as_str().unwrap_or("").to_string(),
    };
    let api_key = match api_key_input {
        Some(ref key) if !key.trim().is_empty() => key.trim().to_string(),
        _ => match crate::secrets::get(crate::secrets::WEATHER_API_KEY) {
            Some(key) => key,
            None => {
                return Err(Box::new(std::io::Error::new(
                    std::io::ErrorKind::Other,
                    "No API key found. Open Settings → Weather API and paste your OpenWeatherMap key.",
                )) as Box<dyn std::error::Error + Send>);
            }
        },
    };
    // Step 2: Fetch weather using OpenWeatherMap REST API
    let url = format!(
        "https://api.openweathermap.org/data/2.5/weather?lat={}&lon={}&appid={}&units=metric",
        resp.lat, resp.lon, api_key
    );
    let weather_resp = reqwest::get(&url).await.map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send>)?;
    let status = weather_resp.status();
    let text = weather_resp.text().await.map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send>)?;
    if !status.is_success() {
        println!("[ERROR] Weather API request failed with status: {}", status);
        return Err(Box::new(std::io::Error::new(std::io::ErrorKind::Other, format!("Weather API error: {}\n{}", status, text))) as Box<dyn std::error::Error + Send>);
    }
    let json: serde_json::Value = serde_json::from_str(&text).map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send>)?;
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
