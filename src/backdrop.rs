use std::cell::RefCell;
use windows::Foundation::Numerics::Vector2;
use windows::Foundation::{IPropertyValue, PropertyValue};
use windows::Graphics::Effects::*;
use windows::System::DispatcherQueueController;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::*;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::D2D1_BORDER_MODE_HARD;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::System::WinRT::Graphics::Direct2D::*;
use windows::Win32::System::WinRT::*;
use windows::core::{GUID, HSTRING, IInspectable, Interface, PCWSTR, Result, implement};

pub struct Backdrop {
    visual: SpriteVisual,
    compositor: Compositor,
    brush: CompositionEffectBrush,
    geometry: CompositionRoundedRectangleGeometry,
    _target: DesktopWindowTarget,
    _queue: Option<DispatcherQueueController>,
}

impl Backdrop {
    pub fn new(hwnd: HWND, existing: Option<&Self>) -> Result<Self> {
        let queue = if existing.is_none() {
            Some(unsafe {
                CreateDispatcherQueueController(DispatcherQueueOptions {
                    dwSize: std::mem::size_of::<DispatcherQueueOptions>() as u32,
                    threadType: DQTYPE_THREAD_CURRENT,
                    apartmentType: DQTAT_COM_STA,
                })?
            })
        } else {
            None
        };
        let compositor = match existing {
            Some(surface) => surface.compositor.clone(),
            None => Compositor::new()?,
        };
        let interop: ICompositorDesktopInterop = compositor.cast()?;
        let target = unsafe { interop.CreateDesktopWindowTarget(hwnd, true)? };
        let visual = compositor.CreateSpriteVisual()?;
        let geometry = compositor.CreateRoundedRectangleGeometry()?;
        visual.SetClip(&compositor.CreateGeometricClipWithGeometry(&geometry)?)?;
        visual.SetBorderMode(CompositionBorderMode::Soft)?;
        let source = CompositionEffectSourceParameter::Create(&HSTRING::from("Desktop"))?;
        let effect: IGraphicsEffect = BlurEffectNode {
            name: RefCell::new(HSTRING::from("Blur")),
            source: source.cast()?,
            blur_amount: 4.0,
        }
        .into();
        let brush = compositor.CreateEffectFactory(&effect)?.CreateBrush()?;
        brush.SetSourceParameter(
            &HSTRING::from("Desktop"),
            &compositor.CreateHostBackdropBrush()?,
        )?;
        visual.SetBrush(&brush)?;
        target.SetRoot(&visual)?;
        Ok(Self {
            visual,
            compositor,
            brush,
            geometry,
            _target: target,
            _queue: queue,
        })
    }
    // Rebind after foreground/minimize transitions and after their DWM animation.
    // This runs on shell events, with no recurring idle redraw.
    pub fn refresh(&self) -> Result<()> {
        self.brush.SetSourceParameter(
            &HSTRING::from("Desktop"),
            &self.compositor.CreateHostBackdropBrush()?,
        )
    }
    pub fn resize(&self, w: i32, h: i32) -> Result<()> {
        let size = Vector2::new(w as f32, h as f32);
        self.geometry.SetSize(size)?;
        self.geometry
            .SetCornerRadius(Vector2::new(size.Y / 2., size.Y / 2.))?;
        self.visual.SetSize(size)
    }
}
#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
struct BlurEffectNode {
    name: RefCell<HSTRING>,
    source: IGraphicsEffectSource,
    blur_amount: f32,
}

impl IGraphicsEffectSource_Impl for BlurEffectNode_Impl {}

impl IGraphicsEffect_Impl for BlurEffectNode_Impl {
    fn Name(&self) -> Result<HSTRING> {
        Ok(self.name.borrow().clone())
    }
    fn SetName(&self, name: &HSTRING) -> Result<()> {
        *self.name.borrow_mut() = name.clone();
        Ok(())
    }
}

impl IGraphicsEffectD2D1Interop_Impl for BlurEffectNode_Impl {
    fn GetEffectId(&self) -> Result<GUID> {
        Ok(CLSID_D2D1GaussianBlur)
    }

    fn GetNamedPropertyMapping(
        &self,
        name: &PCWSTR,
        index: *mut u32,
        mapping: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING,
    ) -> Result<()> {
        let s = unsafe { name.to_string().unwrap_or_default() };
        unsafe {
            match s.as_str() {
                "BlurAmount" => {
                    *index = D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32;
                    *mapping = GRAPHICS_EFFECT_PROPERTY_MAPPING_DIRECT;
                    Ok(())
                }
                "Optimization" => {
                    *index = D2D1_GAUSSIANBLUR_PROP_OPTIMIZATION.0 as u32;
                    *mapping = GRAPHICS_EFFECT_PROPERTY_MAPPING_DIRECT;
                    Ok(())
                }
                "BorderMode" => {
                    *index = D2D1_GAUSSIANBLUR_PROP_BORDER_MODE.0 as u32;
                    *mapping = GRAPHICS_EFFECT_PROPERTY_MAPPING_DIRECT;
                    Ok(())
                }
                _ => Err(windows::core::Error::from(
                    windows::Win32::Foundation::E_INVALIDARG,
                )),
            }
        }
    }

    fn GetPropertyCount(&self) -> Result<u32> {
        Ok(3)
    }

    fn GetProperty(&self, index: u32) -> Result<IPropertyValue> {
        let val: IInspectable = match index {
            0 => PropertyValue::CreateSingle(self.blur_amount)?,
            1 => PropertyValue::CreateUInt32(D2D1_GAUSSIANBLUR_OPTIMIZATION_BALANCED.0 as u32)?,
            2 => PropertyValue::CreateUInt32(D2D1_BORDER_MODE_HARD.0 as u32)?,
            _ => {
                return Err(windows::core::Error::from(
                    windows::Win32::Foundation::E_INVALIDARG,
                ));
            }
        };
        val.cast()
    }

    fn GetSource(&self, index: u32) -> Result<IGraphicsEffectSource> {
        if index == 0 {
            Ok(self.source.clone())
        } else {
            Err(windows::core::Error::from(
                windows::Win32::Foundation::E_INVALIDARG,
            ))
        }
    }

    fn GetSourceCount(&self) -> Result<u32> {
        Ok(1)
    }
}
