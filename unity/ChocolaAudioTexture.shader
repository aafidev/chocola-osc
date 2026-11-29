// ChocolaAudioTexture.shader
// CustomRenderTexture shader that generates an AudioLink-compatible _AudioTexture
// from 4 float material properties (driven by Chocola OSC via VRCFury/Animator).
//
// This does NOT modify the Perplexity shader. It sits alongside it and provides
// the _AudioTexture that the Perplexity shader already reads.
//
// Layout (matches AudioLink 128x64):
//   Row 0 (y=0): Bass    — 128 history frames, col 0 = current
//   Row 1 (y=1): LowMid  — 128 history frames, col 0 = current
//   Row 2 (y=2): HighMid — 128 history frames, col 0 = current
//   Row 3 (y=3): Treble  — 128 history frames, col 0 = current
//   Row 6 (y=6): Waveform — 128 points of synthetic waveform
//
// The Perplexity shader reads:
//   SampleAL(0.0)  -> tex2Dlod(_AudioTexture, float4(0.0, 0.0, 0, 0))  = row 0, col 0
//   SampleAL(0.25) -> tex2Dlod(_AudioTexture, float4(0.25, 0.0, 0, 0)) = row 0, col 32
//   SampleAL(0.5)  -> tex2Dlod(_AudioTexture, float4(0.5, 0.0, 0, 0))  = row 0, col 64
//   SampleAL(0.75) -> tex2Dlod(_AudioTexture, float4(0.75, 0.0, 0, 0)) = row 0, col 96
//
// So we write: bass at col 0, lowmid at col 32, highmid at col 64, treble at col 96
// of row 0. We also write the same values to rows 0-3 col 0 for SampleALHist.
Shader "Hidden/ChocolaAudioTexture"
{
    Properties
    {
        _Bass    ("Bass",    Range(0,1)) = 0
        _LowMid  ("LowMid",  Range(0,1)) = 0
        _HighMid ("HighMid", Range(0,1)) = 0
        _Treble  ("Treble",  Range(0,1)) = 0
        _Overall ("Overall", Range(0,1)) = 0
    }

    SubShader
    {
        Tags { "RenderType"="Opaque" }
        LOD 100

        Pass
        {
            Name "ChocolaAudioTexture"
            CGPROGRAM
            #pragma vertex CustomRenderTextureVertexShader
            #pragma fragment frag
            #pragma target 3.0
            #include "UnityCustomRenderTexture.cginc"

            float _Bass, _LowMid, _HighMid, _Treble, _Overall;

            float4 frag(v2f_customrendertexture i) : SV_Target
            {
                // i.localTexcoord.xy maps to the 128x64 texture
                // x: 0..1 (128 pixels), y: 0..1 (64 pixels)
                uint px = (uint)(i.localTexcoord.x * 128.0);
                uint py = (uint)(i.localTexcoord.y * 64.0);

                float val = 0;

                // Rows 0-3: 4-band history. Col 0 = current value.
                // We write the current value at col 0 and decay it across cols 1-127
                // so SampleALHist gets a trail.
                if (py == 0) // Bass row
                {
                    if (px == 0)
                        val = _Bass;
                    else
                        val = _Bass * exp(-(float)px * 0.05);
                }
                else if (py == 1) // LowMid row
                {
                    if (px == 0)
                        val = _LowMid;
                    else
                        val = _LowMid * exp(-(float)px * 0.05);
                }
                else if (py == 2) // HighMid row
                {
                    if (px == 0)
                        val = _HighMid;
                    else
                        val = _HighMid * exp(-(float)px * 0.05);
                }
                else if (py == 3) // Treble row
                {
                    if (px == 0)
                        val = _Treble;
                    else
                        val = _Treble * exp(-(float)px * 0.05);
                }
                // Row 6: Waveform — synthetic sine scaled by overall amplitude
                else if (py == 6 || py == 7)
                {
                    float w = sin((float)px / 128.0 * 6.28318 * 4.0 + _Time.y * 8.0);
                    val = w * 0.5 * (0.2 + _Overall);
                }

                return float4(val, val, val, 1);
            }
            ENDCG
        }
    }
}